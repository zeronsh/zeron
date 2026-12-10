ui.theme.strict("warn")
local ds = require("@ds")
local Dropdown = require("@ds/dropdown")
local SidebarTypes = require("@ds/sidebar")
local ComposerTypes = require("@ds/composer")
local context_menu_page = require("@demos/context_menu")
local command_palette_page = require("@demos/command_palette")
local transcript_page = require("@demos/transcript")
local syntax_page = require("@demos/syntax")
local files_page = require("@demos/files")
local code_editor_page = require("@demos/code_editor")
local primitives_groups = require("@demos/primitives")
local patterns_groups = require("@demos/patterns")
-- Which of Zeron's built-in plugins run (Orchestrators' demos here).
local plugins = require("@account/plugins")
-- The styleguide's Foundations pages (styleguide/pages), first in the sidebar.
local styleguide_pages = require("@styleguide/pages")
-- Its contents: parts and chapters, a find field (styleguide/nav).
local styleguide_nav = require("@styleguide/nav")
-- Its chapters, which the Orchestrators plugin's pages join while it's on.
local styleguide_chapters = require("@styleguide/chapters")
local icon_sizes = require("@ds/icon_sizes")
local styleguide_board = require("@styleguide/doc/board")
-- Each Primitives page's state grids (styleguide/states), over its examples.
local styleguide_states = require("@styleguide/states") :: { [string]: () -> { any } }
local motion = require("@ds/motion")
ds.setup()

local dark = ui.persist("dark", true)
local frosted = ds.material.frosted
local page = ui.persist("page", "buttons")
local router: Router
local function page_of(name: string): string
	return if name == "sidebar_session" then "sidebar" else name
end
local function on_page(id: string): boolean
	return page_of(router.route:get().name) == id
end
-- The windows' own chrome (the traffic lights) in the theme shown.
-- (Where there is no host, as in a test, there is no chrome to follow.)
ui.effect(function()
	local d = dark:get()
	pcall(ui.invoke, "appearance", d)
end)
local picked = ui.state("picked", 2)
local on = ui.state("on", true)
local density = ui.state("density", "regular")
local project = ui.state("project", "comet-native" :: string?)
local draft = ui.state("draft", "")
local turn = ui.state("turn", "idle")
local running = ui.computed(function(): boolean
	return turn:get() == "running"
end)
local model = ui.state("model", "opus" :: string?)
local access = ui.state("access", "full" :: string?)
local plan = ui.state("plan", false)
local checkout = ui.state("checkout", "worktree" :: string?)
local device = ui.state("device", "mac" :: string?)
local DEVICES: { ds.ComposerDevice } = {
	{ value = "mac", label = "MacBook Pro", you = true },
	{ value = "devbox", label = "devbox" },
	{ value = "studio", label = "studio", offline = true },
	{ value = "cloud", label = "Cloud", cloud = true },
}
local branch = ui.state("branch", "zeron/zgx-onboarding-design-system" :: string?)
local HARNESSES: { ds.Harness } = {
	{ id = "claude", label = "Claude", mark = "claude" },
	{ id = "codex", label = "Codex", mark = "openai" },
	{ id = "grok", label = "Grok", mark = "grok" },
	{ id = "cursor", label = "Cursor", mark = "cursor" },
	{ id = "opencode", label = "OpenCode", mark = "opencode" },
	{ id = "devin", label = "Devin", mark = "devin" },
	{ id = "antigravity", label = "Antigravity", mark = "antigravity" },
	{ id = "pi", label = "Pi", mark = "pi" },
	{ id = "hermes", label = "Hermes", mark = "hermes" },
	{ id = "muse", label = "Muse", mark = "muse" },
}
local CLAUDE_EFFORT = {
	{ value = "low", label = "Low" },
	{ value = "medium", label = "Medium" },
	{ value = "high", label = "High" },
	{ value = "xhigh", label = "Extra high" },
	{ value = "max", label = "Max" },
}
local GPT_EFFORT = {
	{ value = "minimal", label = "Minimal" },
	{ value = "low", label = "Low" },
	{ value = "medium", label = "Medium" },
	{ value = "high", label = "High" },
	{ value = "xhigh", label = "Extra high" },
}
local MODELS: { ds.Model } = {
	{ value = "opus", label = "Opus 5.5", harness = "claude", efforts = CLAUDE_EFFORT, effort = "high", fast = true },
	{ value = "sonnet", label = "Sonnet 5.5", harness = "claude", efforts = CLAUDE_EFFORT, effort = "medium" },
	{ value = "fable", label = "Fable 5.1", harness = "claude", efforts = CLAUDE_EFFORT, effort = "high" },
	{ value = "haiku", label = "Haiku 5.5", harness = "claude" },
	{ value = "opus-5", label = "Opus 5", harness = "claude", efforts = CLAUDE_EFFORT, effort = "high" },
	{ value = "sonnet-5", label = "Sonnet 5", harness = "claude", efforts = CLAUDE_EFFORT, effort = "medium" },
	{ value = "haiku-5", label = "Haiku 5", harness = "claude" },
	{ value = "opus-4-5", label = "Opus 4.5", harness = "claude", efforts = CLAUDE_EFFORT, effort = "high" },
	{ value = "sonnet-4-5", label = "Sonnet 4.5", harness = "claude", efforts = CLAUDE_EFFORT, effort = "medium" },
	{ value = "haiku-4-5", label = "Haiku 4.5", harness = "claude" },
	{ value = "gpt", label = "GPT-5.5", harness = "codex", efforts = GPT_EFFORT, effort = "medium", fast = true },
	{ value = "gpt-codex", label = "GPT-5.5 Codex", harness = "codex", efforts = GPT_EFFORT, effort = "high" },
	{ value = "gpt-mini", label = "GPT-5.5 Mini", harness = "codex", efforts = GPT_EFFORT, effort = "low" },
	{
		value = "grok",
		label = "Grok 5",
		harness = "grok",
		efforts = { { value = "low", label = "Low" }, { value = "high", label = "High" } },
		effort = "high",
	},
	{ value = "grok-fast", label = "Grok 5 Fast", harness = "grok" },
	{ value = "composer", label = "Composer 2", harness = "cursor" },
	{ value = "auto", label = "Auto", harness = "cursor" },
	{ value = "big-pickle", label = "Big Pickle", harness = "opencode" },
	{ value = "devin-2", label = "Devin 2", harness = "devin" },
	{
		value = "fusion",
		label = "Fusion",
		harness = "devin",
		efforts = { { value = "low", label = "Low" }, { value = "medium", label = "Medium" }, { value = "high", label = "High" }, { value = "xhigh", label = "Extra high" } },
		effort = "high",
		fast = true,
		options = {
			{ id = "lead", label = "Lead", default = "fable", choices = { { id = "fable", label = "Claude Fable 5.1" }, { id = "sol", label = "GPT-6 Sol" } } },
			{ id = "sidekick", label = "Sidekick", default = "swe-medium", choices = { { id = "swe-medium", label = "SWE-2 Medium" }, { id = "swe-high", label = "SWE-2 High" } } },
		},
	},
	{ value = "gemini", label = "Gemini 3 Pro", harness = "antigravity", efforts = GPT_EFFORT, effort = "medium" },
	{ value = "pi-default", label = "Pi", harness = "pi" },
	{ value = "hermes-4", label = "Hermes 4", harness = "hermes" },
	{ value = "muse-1", label = "Muse 1", harness = "muse" },
}
local effort = ui.state("effort", "high" :: string?)
local fast = ui.state("fast", false)
local options = ui.state("model_options", {} :: { [string]: string })
local demo_effort = ui.state("demo_effort", "xhigh" :: string?)
local BRANCHES: { Dropdown.Item } = {
	{ value = "main", label = "main" },
	{ value = "zeron/zgx-onboarding-design-system", label = "zeron/zgx-onboarding-design-system" },
	{ value = "zeron/composer", label = "zeron/composer" },
}

-- The window as Zeron's is laid out (screens/shell, ds/sidebar,
-- ds/title_bar): the top bar's strip, and under it two cards set into the
-- window, the sidebar's and the page's, the window's gap round and between
-- them. (Geometry, not spacing: Zeron's own numbers.)
local TOP = 42
local GAP = (ui.theme.get("zeron.inset.gap") :: number?) or 4
-- The width of the bar's switches, as the title bar measures it.
local bar_actions_w = ui.state("styleguide_bar_actions_w", 0)
local FOOT = 5
-- The sidebar's width, as Zeron's (screens/shell/fit_policy): its default,
-- the least its rows read at, the most; dragged at its edge, kept across
-- launches, and always leaving the page this much.
local SIDEBAR_W, SIDEBAR_MIN, SIDEBAR_MAX, PAGE_MIN = 272, 242, 400, 420
local sidebar_w = ui.persist("styleguide_sidebar_w", SIDEBAR_W)
-- Folded away (⌘B, the title bar's toggle), kept across launches.
local collapsed = ui.persist("styleguide_collapsed", false)
-- The width it takes now: its width, or 0 folded away; eased on the
-- column's motion as it folds and opens (ds/motion `column`), followed at
-- once as its edge is dragged.
local nav_w = ui.state("nav_w", if collapsed:peek() then 0 else sidebar_w:peek())
-- (Open, at its width: a reload keeps the old width's state otherwise.)
if not collapsed:peek() then
	nav_w:set(sidebar_w:peek())
end
local function show_sidebar(open: boolean)
	collapsed:set(not open)
	anime.animate(nav_w, motion.column(nav_w:peek(), if open then sidebar_w:peek() else 0))
end
ui.command {
	id = "styleguide.toggle_sidebar",
	title = "Toggle sidebar",
	menu = "View",
	-- (As the app's own ⌘B, screens/shell/keys: reserved, its key a
	-- function.)
	key = function(): string?
		return "cmd+b"
	end,
	reserved = true,
	run = function()
		show_sidebar(collapsed:peek())
	end,
}
ui.command {
	id = "styleguide.find",
	title = "Find a page",
	menu = "View",
	-- (The Command palette page keeps ⌘K for itself while it shows.)
	key = function(): string?
		return if ui.shared("styleguide.palette_shows", false):get() then nil else "cmd+k"
	end,
	reserved = true,
	run = function()
		styleguide_nav.start_finding()
	end,
}
local root = ui.ref()
-- A page's room in its card: at most this wide, centred, so a board reads
-- as one column whatever the window.
local MEASURE = 1040
-- How far a page fades at its card's top and foot as it scrolls there.
local FADE = 24

-- `foot`: pinned to the bottom of the page, over it (a chat's composer).
-- (`fill`: the page fills the window rather than scrolling in it, its demo
-- growing into the room left: for a demo with its own scroll views, a
-- transcript's or an editor's, so a wheel gesture over it never moves the
-- page instead.)
-- (`board`: the page draws its own header, a styleguide board, so its
-- `about` isn't shown over it.)
-- (`source`: the files the page shows, printed under its title.)
type Page = {
	id: string,
	title: string,
	about: string,
	demo: () -> Node,
	foot: (() -> Node)?,
	fill: boolean?,
	board: boolean?,
	source: string?,
}
type Group = { title: string, pages: { Page } }

local function row(...: Child): Node
	return ui.row { gap = "$space.3", items = "center", flex_wrap = true, ... }
end

-- A titled run of examples on a page (demos/kit: its name over a card).
local block = require("@demos/kit").block

local GROUPS: { Group } = {
	{
		title = "Foundations",
		pages = {
			{
				id = "palette",
				title = "Palette",
				about = "Every hue by step, as Tailwind's: the same lightness at a step in any hue. The themes pick from it; a screen or a piece takes a token, never a step.",
				demo = function()
					-- The hues and steps as ds/palette has them (tools/palette.py
					-- writes it): its hues in the wheel's order, any new one
					-- after them; the steps in number order.
					local palette = require("@ds/palette") :: { [string]: { [string]: string } }
					local WHEEL = {
						"gray", "red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal",
						"cyan", "sky", "blue", "indigo", "violet", "purple", "fuchsia", "pink", "rose",
					}
					local HUES: { string } = {}
					for _, hue in WHEEL do
						if palette[hue] then
							table.insert(HUES, hue)
						end
					end
					local extra: { string } = {}
					for hue in palette do
						if not table.find(WHEEL, hue) then
							table.insert(extra, hue)
						end
					end
					table.sort(extra)
					for _, hue in extra do
						table.insert(HUES, hue)
					end
					local STEPS: { string } = {}
					for step in palette[HUES[1]] do
						table.insert(STEPS, step)
					end
					table.sort(STEPS, function(a: string, b: string): boolean
						return (tonumber(a) or 0) < (tonumber(b) or 0)
					end)
					-- The step under the pointer or the keys, named with its value.
					local shown = ui.state("styleguide_palette_shown", "")
					local SWATCH, NAME = 44, 64
					local head: { Node } = { ui.div { w = NAME, shrink = 0 } }
					for _, step in STEPS do
						table.insert(head, ui.text { step, font = "$font.mono", text_size = "$font.size.xs", line_height = "$font.line.xs", color = "$text.tertiary", w = SWATCH, shrink = 0, align = "center" })
					end
					local rows: { Node } = { ui.row { gap = "$zeron.space.hair", table.unpack(head) } }
					for _, hue in HUES do
						local cells: { Node } = { ds.Text { hue, style = "caption", tone = "secondary", w = NAME, shrink = 0 } }
						for _, step in STEPS do
							local name = `palette.{hue}.{step} {palette[hue][step]}`
							table.insert(cells, ui.div {
								w = SWATCH,
								h = 28,
								shrink = 0,
								rounded = "$radius.sm",
								bg = `$palette.{hue}.{step}`,
								tooltip = name,
								label = name,
								focusable = true,
								focus = require("@ds/control").ring,
								on_hover = function(inside: boolean)
									if inside then
										shown:set(name)
									end
								end,
								on_focus = function()
									shown:set(name)
								end,
							})
						end
						table.insert(rows, ui.row { gap = "$zeron.space.hair", items = "center", table.unpack(cells) })
					end
					table.insert(rows, ui.row {
						pt = "$space.3",
						gap = "$space.2",
						items = "center",
						ds.Text { "Step", style = "caption", tone = "tertiary", w = NAME, shrink = 0 },
						ds.Text {
							function(): string
								local v = shown:get()
								return if v == "" then "Point at a step, or Tab to one" else v
							end,
							style = "mono",
						},
					})
					return ui.column { gap = "$zeron.space.hair", table.unpack(rows) }
				end,
			},
			(function(): Page
				local ok, result = pcall(function()
					return require("@demos/theme_library")
				end)
				if ok then
					return result
				end
				return {
					id = "theme-library",
					title = "Theme library",
					about = "This page didn't load.",
					demo = function()
						return ui.text { tostring(result), literal = true, wrap = true, font = "$font.mono", text_size = "$font.size.sm", color = "$danger" }
					end,
				}
			end)(),
		},
	},
	{
		title = "Actions",
		pages = {
			{
				id = "buttons",
				title = "Buttons",
				about = "One primary per screen; secondary beside it; ghost for the way back.",
				demo = function()
					return ui.column {
						gap = "$space.6",
						block(
							"Tones",
							row(
								ds.Button { "Continue" },
								ds.Button { "Secondary", tone = "secondary" },
								ds.Button { "Back", tone = "ghost" },
								ds.Button { "Accent", tone = "accent" }
							)
						),
						block(
							"Sizes",
							row(
								ds.Button { "Small", size = "sm" },
								ds.Button { "Medium" },
								ds.Button { "Large", size = "lg" }
							)
						),
						block(
							"Shapes",
							row(
								ds.Button { "Continue", shape = "pill" },
								ds.Button { "Secondary", tone = "secondary", shape = "pill" },
								ds.Button { "Back", tone = "ghost", shape = "pill" },
								ds.Button { "Accent", tone = "accent", shape = "pill" }
							)
						),
						block(
							"With an icon",
							row(
								ds.Button { ds.Icon { name = "plus" }, "New chat" },
								ds.Button { tone = "secondary", ds.Icon { name = "copy" }, "Copy" },
								ds.Button { tone = "ghost", ds.Icon { name = "refresh" }, "Retry" },
								ds.Button { tone = "accent", "Open", ds.Icon { name = "arrow-up-right" } },
								ds.Button { tone = "secondary", shape = "pill", "Continue", ds.Icon { name = "arrow-right" } }
							)
						),
						block(
							"Icon only",
							row(
								ds.Button { icon = true, label = "New", ds.Icon { name = "plus" } },
								ds.Button { icon = true, tone = "secondary", label = "Settings", ds.Icon { name = "settings-minimalistic" } },
								ds.Button { icon = true, tone = "ghost", label = "More", ds.Icon { name = "more-horizontal" } },
								ds.Button { icon = true, tone = "accent", label = "Done", ds.Icon { name = "check" } },
								ds.Button { icon = true, tone = "ghost", label = "Delete", ds.Icon { name = "trash-bin-minimalistic" } }
							),
							row(
								ds.Button { icon = true, size = "sm", tone = "secondary", label = "Edit", ds.Icon { name = "pen", size = icon_sizes.sm } },
								ds.Button { icon = true, tone = "secondary", label = "Edit", ds.Icon { name = "pen" } },
								ds.Button { icon = true, size = "lg", tone = "secondary", label = "Edit", ds.Icon { name = "pen", size = icon_sizes.lg } },
								ds.Button { icon = true, shape = "pill", tone = "secondary", label = "Close", ds.Icon { name = "close" } },
								ds.Button { icon = true, shape = "pill", size = "lg", label = "Send", ds.Icon { name = "arrow-right", size = icon_sizes.lg } }
							)
						),
						block("States", row(ds.Button { "Disabled", disabled = true }, ds.Button { icon = true, disabled = true, label = "Add", ds.Icon { name = "plus" } })),
					}
				end,
			},
		},
	},
	{
		title = "Inputs",
		pages = {
			{
				id = "switch",
				title = "Switch",
				about = "A groove and a knob that springs across it; on, the groove fills with the accent.",
				demo = function()
					return block(
						"States",
						row(
							ds.Switch { value = on, label = "Example" },
							ds.Text {
								function()
									return if on:get() then "On" else "Off"
								end,
								tone = "secondary",
							}
						)
					)
				end,
			},
			(function(): Page
				local ok, result = pcall(function()
					return require("@demos/composer")
				end)
				if ok then
					return result
				end
				return {
					id = "composer",
					title = "Composer",
					about = "This page didn't load.",
					demo = function()
						return ui.text { tostring(result), literal = true, wrap = true, font = "$font.mono", text_size = "$font.size.sm", color = "$danger" }
					end,
				}
			end)(),
		},
	},
	{
		title = "Choices",
		pages = {
			{
				id = "segmented",
				title = "Segmented",
				about = "One of a few options, a flat thumb springing to the chosen one. Tab lands on the chosen segment; the arrows move it.",
				demo = function()
					return block(
						"Options",
						row(
							ds.Segmented {
								label = "Density",
								value = density,
								options = {
									{ value = "compact", label = "Compact" },
									{ value = "regular", label = "Regular" },
									{ value = "roomy", label = "Roomy" },
								},
							}
						)
					)
				end,
			},
		},
	},
	{
		title = "Menus",
		pages = {
			{
				id = "dropdown",
				title = "Dropdown",
				about = "A compact trigger that opens a panel: a search, the items it filters, actions below.",
				demo = function()
					local PROJECTS: { Dropdown.Item } = {
						{ value = "tidepool", label = "tidepool" },
						{ value = "comet-native", label = "comet-native" },
						{ value = "zgx", label = "zgx" },
						{ value = "zui", label = "zui" },
						{ value = "landing", label = "landing" },
						{ value = "atlas", label = "atlas" },
						{ value = "beacon", label = "beacon" },
						{ value = "cinder", label = "cinder" },
						{ value = "delta-ops", label = "delta-ops" },
						{ value = "ember", label = "ember" },
						{ value = "fjord", label = "fjord" },
						{ value = "glacier", label = "glacier" },
						{ value = "harbor", label = "harbor" },
						{ value = "indigo", label = "indigo" },
						{ value = "juniper", label = "juniper" },
						{ value = "kestrel", label = "kestrel" },
						{ value = "lumen", label = "lumen" },
						{ value = "meridian", label = "meridian" },
						{ value = "nimbus", label = "nimbus" },
						{ value = "orbit", label = "orbit" },
					}
					return block(
						"Project",
						row(
							ds.Dropdown {
								value = project,
								label = "Project",
								icon = "folder",
								placeholder = "No project",
								search = "Search projects…",
								items = PROJECTS,
								actions = {
									{ label = "New project", icon = "plus" },
									{
										label = "Don't work in a project",
										icon = "close",
										on_click = function()
											project:set(nil)
										end,
									},
								},
							}
						)
					)
				end,
			},
			{
				id = "model-picker",
				title = "Model picker",
				about = "An agent's models by tab, searched, then the chosen model's reasoning: a slider whose fill is a field of characters, busier the harder it thinks.",
				demo = function()
					return ui.column {
						gap = "$space.6",
						block(
							"Picker",
							row(ds.ModelPicker {
								model = model,
								effort = effort,
								fast = fast,
								options = options,
								harnesses = HARNESSES,
								models = MODELS,
								tone = "filled",
							})
						),
						block(
							"Slider",
							ui.div {
								w = 280,
								ds.EffortSlider { value = demo_effort, levels = CLAUDE_EFFORT, title = "REASONING" },
							}
						),
					}
				end,
			},
		},
	},
	{
		title = "Shell",
		pages = {
			{
				id = "sidebar",
				title = "App shell",
				fill = true,
				about = "The window as Zeron's: its title bar, its sidebar (grouped, sorted, your sections, dragged), a new chat over its wallpaper, a session's page, the composer travelling between them.",
				demo = function()
					local compact = ui.persist("demo_sidebar_compact", true)
					local collapsed = ui.state("demo_sidebar_collapsed", false)
					local chosen = ui.state("demo_sidebar_selected", "s-onboarding" :: string?)
					local pinned: { SidebarTypes.Session } = {
						{ id = "s-release", created = "1d", title = "Release v0.2.130", status = "approval", time = "2m", agent = "claude", device = "MacBook Pro", branch = "release/v0.2.130", pr = { number = 1092, state = "open", title = "Bump version to v0.2.130" } },
					}
					local projects: { SidebarTypes.Project } = {
						{
							id = "zeron",
							name = "Zeron",
							src = "assets/favicons/zeron.png",
							hue = "violet",
							sessions = {
								{ id = "s-onboarding", created = "2d", title = "Onboarding in zgx", status = "working", time = "now", agent = "claude", device = "MacBook Pro", branch = "zeron/zgx-onboarding", pr = { number = 1094, state = "draft", title = "zgx onboarding and design system" } },
								{ id = "s-rebase", created = "5h", title = "Which branch should this rebase onto?", status = "input", time = "4m", agent = "openai", device = "devbox", branch = "main" },
								{ id = "s-presence", created = "1d", title = "Rename the presence room", status = "done", time = "12m", agent = "claude", device = "MacBook Pro", branch = "presence-rename", pr = { number = 1088, state = "merged", title = "Rename the presence room" } },
								{ id = "s-flaky", created = "3d", title = "Fix the flaky local_first test", status = "failed", time = "1h", agent = "openai", device = "studio", branch = "fix/local-first" },
								{ id = "s-battery", created = "4h", title = "Battery drain on idle spinners", time = "3h", agent = "claude", device = "MacBook Pro", branch = "perf/spinners" },
								{ id = "s-ios", created = "1w", title = "Port the reasoning slider to iOS", time = "1d", agent = "cursor", device = "MacBook Pro", branch = "ios/slider" },
							},
						},
						{
							id = "zgx",
							name = "zgx",
							src = "assets/favicons/zgx.png",
							hue = "blue",
							sessions = {
								{ id = "s-bands", created = "6h", title = "Faded box outside a popup panics", status = "done", time = "8m", agent = "claude", device = "MacBook Pro", branch = "fix/band-strips", pr = { number = 950, state = "merged", title = "A faded box outside a popup's target skips its bands" } },
								{ id = "s-ring", created = "3d", title = "Themable focus ring width", time = "2h", agent = "claude", device = "MacBook Pro", branch = "focus-ring-width", pr = { number = 951, state = "closed", title = "A themable focus ring width" } },
							},
						},
						{
							id = "edge",
							name = "Edge",
							hue = "emerald",
							sessions = {
								{ id = "s-ws3", created = "1h", title = "Room socket goes deaf after auto-pong", status = "working", time = "now", agent = "openai", device = "devbox", branch = "ws3/pong" },
								{ id = "s-staging", created = "2w", title = "Staging deploy wedged on vault", time = "2d", agent = "grok", device = "studio", branch = "staging" },
							},
						},
						{
							id = "ios",
							name = "iOS",
							src = "assets/favicons/ios.png",
							hue = "sky",
							sessions = {
								{ id = "s-duo", created = "2d", title = "Fold rebuilds the session page", status = "input", time = "20m", agent = "claude", device = "MacBook Pro", branch = "ios/duo-fold" },
								{ id = "s-tf", created = "1w", title = "TestFlight build 98 looks old", time = "3d", agent = "openai", device = "MacBook Pro", branch = "main" },
							},
						},
						{
							id = "marigold",
							name = "Marigold",
							hue = "amber",
							src = "assets/favicons/marigold.png",
							sessions = {
								{ id = "s-garden", created = "30m", title = "Seed packets print upside down", status = "working", time = "now", agent = "claude", device = "studio", branch = "print/packets" },
								{ id = "s-frost", created = "5d", title = "Frost dates for the southern hemisphere", time = "6h", agent = "openai", device = "studio", branch = "frost/south" },
							},
						},
						{
							id = "flint",
							name = "Flint",
							hue = "gray",
							src = "assets/favicons/flint.png",
							sessions = {
								{ id = "s-ledger", created = "2h", title = "Ledger totals round twice", status = "done", time = "40m", agent = "claude", device = "MacBook Pro", branch = "ledger/rounding" },
							},
						},
						{
							id = "android",
							name = "Android",
							hue = "lime",
							sessions = {
								{ id = "s-emu", created = "6d", title = "Emulator needs more disk", status = "failed", time = "1h", agent = "claude", device = "MacBook Pro", branch = "android/app" },
							},
						},
						{
							id = "website",
							name = "Website",
							hue = "rose",
							sessions = {
								{ id = "s-pricing", created = "3w", title = "Pricing page copy", status = "done", time = "5h", agent = "cursor", device = "MacBook Pro", branch = "site/pricing" },
								{ id = "s-og", created = "2w", title = "Open graph images", time = "1w", agent = "claude", device = "MacBook Pro", branch = "site/og" },
							},
						},
					}
					local many = ui.persist("demo_sidebar_many", false)
					local HUES = { "red", "orange", "amber", "lime", "green", "emerald", "teal", "cyan", "sky", "blue", "indigo", "violet", "purple", "fuchsia", "pink", "rose" }
					local WORDS = { "Fix", "Port", "Refactor", "Speed up", "Test", "Design", "Rename", "Wire up", "Clean up", "Document" }
					local THINGS = { "the sync engine", "presence badges", "the composer dock", "image uploads", "the rail", "folds", "the transcript", "model catalogs", "the updater", "worktrees" }
					local STATES: { ds.StatusKind? } = { "working", "input", "approval", "done", "failed", nil, nil, nil, nil, nil }
					local AGENTS: { ds.MarkName } = { "claude", "openai", "cursor", "grok" }
					local DEVICES_OF = { "MacBook Pro", "devbox", "studio" }
					local AGES = { "now", "3m", "20m", "1h", "4h", "1d", "3d", "1w" }
					local extra: { SidebarTypes.Project } = {}
					for pi = 1, 40 do
						local sessions: { SidebarTypes.Session } = {}
						for si = 1, 25 do
							local n = pi * 31 + si * 7
							table.insert(sessions, {
								id = `x-{pi}-{si}`,
								title = `{WORDS[n % #WORDS + 1]} {THINGS[(n // 3) % #THINGS + 1]}`,
								status = STATES[n % #STATES + 1],
								time = AGES[(n // 5) % #AGES + 1],
								created = AGES[(n // 2) % #AGES + 1],
								agent = AGENTS[n % #AGENTS + 1],
								device = DEVICES_OF[n % #DEVICES_OF + 1],
								branch = `work/{pi}-{si}`,
							})
						end
						table.insert(extra, { id = `x-{pi}`, name = `Project {pi}`, hue = HUES[pi % #HUES + 1], sessions = sessions })
					end
					local function projects_for(lots: boolean): { SidebarTypes.Project }
						if not lots then
							return projects
						end
						local all = table.clone(projects)
						for _, p in extra do
							table.insert(all, p)
						end
						return all
					end
					local by_id: { [string]: SidebarTypes.Session } = {}
					for _, p in extra do
						for _, s in p.sessions do
							by_id[s.id] = s
						end
					end
					for _, s in pinned do
						by_id[s.id] = s
					end
					for _, p in projects do
						for _, s in p.sessions do
							by_id[s.id] = s
						end
					end
					-- A window: its title bar (the window's buttons, and the
					-- sidebar's toggle beside them, where it stays at any width),
					-- the sidebar, the open session.
					-- The title bar's room: the top the main window gives its
					-- sidebar and page (screens/shell/init, page), so this page's
					-- start where the shipping ones do; a new chat's composer
					-- centres under the chat's own title bar (screens/chat/dock).
					local SHELL_TOP = 42
					local TITLE_H = require("@app/screens/chat/dock").TITLE_H
					-- What the page shows behind it: a picture, as ds.Wallpaper draws
					-- one (a card scene's sky standing in for your own), its effect.
					local wallpaper = ui.persist("demo_sidebar_wallpaper", "violet-dusk")
					if wallpaper:peek() ~= "none" and wallpaper:peek() ~= "violet-dusk" and wallpaper:peek() ~= "aurora" and wallpaper:peek() ~= "blossom" then
						wallpaper:set("violet-dusk")
					end
					local demo_files = ui.state("demo_sidebar_files", false)
					local side_w = ui.persist("demo_sidebar_width", 256)
					local side_mode = ui.persist("demo_sidebar_mode", "rail")
					local organize = ui.persist("demo_sidebar_organize", "project" :: SidebarTypes.Organize)
					local sort = ui.persist("demo_sidebar_sort", "updated" :: SidebarTypes.Sort)
					local places = ui.persist("demo_sidebar_places", { pinned = { "s-release" }, sections = {} } :: SidebarTypes.Places)
					local details: SidebarTypes.Details = {
						branch = ui.persist("demo_sidebar_show_branch", true),
						pr = ui.persist("demo_sidebar_show_pr", true),
						harness = ui.persist("demo_sidebar_show_harness", true),
						project_icon = ui.persist("demo_sidebar_show_project_icon", true),
						location = ui.persist("demo_sidebar_show_location", true),
					}
					local MARA: SidebarTypes.User = { id = "mara", name = "Mara Okafor" }
					-- The sidebar, or (`island`) its rail.
					-- (Its projects a function of the Many switch: the sidebar moves
					-- its rows in place rather than being made again.)
					local function sidebar(island: boolean): Node
						return ds.Sidebar {
							compact = compact,
							organize = organize,
							sort = sort,
							places = places,
							details = details,
							here = "MacBook Pro",
							collapsed = collapsed,
							island = island,
							width = side_w,
							selected = chosen,
							pinned = pinned,
							projects = function(): { SidebarTypes.Project }
								return projects_for(many:get())
							end,
							user = MARA,
							top = SHELL_TOP,
							on_new = function()
								chosen:set(nil)
							end,
						}
					end
					local effect = ui.persist("demo_sidebar_effect", "dither")
					if effect:peek() == "blur" then
						effect:set("none")
					end
					local faded = ui.persist("demo_sidebar_faded", true)
					local intensity = ui.persist("demo_sidebar_intensity", "medium")
					local density = ui.persist("demo_sidebar_density", "medium")
					ui.effect(function()
						local id = chosen:get()
						local now = router.route:peek()
						if page_of(now.name) ~= "sidebar" then
							return
						end
						if id == nil then
							if now.name ~= "sidebar" then
								router.navigate("sidebar")
							end
						elseif now.name == "sidebar" then
							router.replace("sidebar_session", { id = id })
						elseif now.params.id ~= id then
							router.navigate("sidebar_session", { id = id })
						end
					end)
					ui.effect(function()
						local now = router.route:get()
						if now.name == "sidebar_session" then
							if chosen:peek() ~= now.params.id then
								chosen:set(now.params.id)
							end
						elseif now.name == "sidebar" and chosen:peek() ~= nil then
							chosen:set(nil)
						end
					end)
					local px = ui.state("demo_sidebar_px", 0.5)
					local py = ui.state("demo_sidebar_py", 0.5)
					local page_ref = ui.ref()
					local DOCK: SpringOptions = { stiffness = 730, damping = 54 }
					local dock_ref = ui.ref()
					local project = ui.state("demo_sidebar_project", "zeron" :: string?)
					local project_choices: { ComposerTypes.Project } = {}
					for _, p in projects do
						table.insert(project_choices, { value = p.id, label = p.name, hue = p.hue, src = p.src })
					end
					local function composer(placeholder: string, below: (boolean | () -> boolean)?): Node
						return ds.Composer {
							value = draft,
							placeholder = placeholder,
							expanded = below,
							menus_below = below,
							project = project,
							projects = project_choices,
							on_new_project = function() end,
							running = running,
							access = access,
							plan = plan,
							model = model,
							effort = effort,
							fast = fast,
							harnesses = HARNESSES,
							models = MODELS,
							device = device,
							devices = DEVICES,
							checkout = checkout,
							branch = branch,
							branches = BRANCHES,
							context = 0.66,
							on_stop = function()
								turn:set("idle")
							end,
							on_send = function()
								turn:set("running")
							end,
						}
					end
					local function new_chat(): boolean
						return chosen:get() == nil
					end
					local art = ds.Wallpaper {
						key = function(): string
							local w = wallpaper:get()
							return if w == "none" then "" else w
						end,
						content = function(scene: string): Node
							return ds.wallpaper.Picture { src = `assets/cards/{scene}/sky.webp`, w = 576, h = 768 }
						end,
						picture = function(): any
							return { w = 576, h = 768 }
						end,
						effect = effect,
						shown = new_chat,
						intensity = intensity,
						density = density,
						faded = faded,
						width = 820,
					}
					local pane = ui.column {
						ref = page_ref,
						grow = 1,
						min_w = 0,
						h_full = true,
						relative = true,
						overflow = "hidden",
						on_pointer_move = function(e)
							local w = page_ref.width or 1
							local h = page_ref.height or 1
							px:set(math.clamp((e.local_x or 0) / w, 0, 1))
							py:set(math.clamp((e.local_y or 0) / h, 0, 1))
						end,
						on_hover = function(inside: boolean)
							if not inside then
								px:set(0.5)
								py:set(0.5)
							end
						end,
						art,
						ui.presence(function(): string?
							return if by_id[chosen:get() or ""] then "session" else nil
						end, function(): Node
							local last = by_id[chosen:peek() or ""]
							local function session(): SidebarTypes.Session
								local s = by_id[chosen:get() or ""]
								if s then
									last = s
								end
								return last :: SidebarTypes.Session
							end
							return ui.column {
								absolute = true,
								left = 0,
								right = 0,
								top = SHELL_TOP,
								bottom = 0,
								px = "$space.6",
								pt = "$space.6",
								pb = "$space.4",
								gap = "$space.2",
								ds.Text {
									function(): string
										return session().title
									end,
									style = "heading",
								},
								ui.presence(function(): ds.StatusKind?
									return session().status
								end, function(kind: ds.StatusKind): Node
									return ds.Status {
										kind = kind,
										since = if kind == "working" then os.time() - 47 else nil,
									}
								end),
								ds.Text {
									function(): string
										local s = session()
										return `{s.device} · {s.branch}`
									end,
									style = "caption",
									tone = "tertiary",
								},
							}
						end, { absolute = true, left = 0, right = 0, top = 0, bottom = 0 }),
						ui.row {
							absolute = true,
							left = 0,
							right = 0,
							bottom = 16,
							px = "$space.6",
							justify = "center",
							y = ui.spring(ui.computed(function(): number
								if not new_chat() then
									return 0
								end
								local page = page_ref.height or 0
								local tall = dock_ref.height or 52
								local hero = TITLE_H + (page - TITLE_H - 96) / 2
								local docked = page - 16 - tall / 2
								return hero - docked
							end), DOCK),
							ui.div {
								ref = dock_ref,
								w_full = true,
								max_w = ui.spring(ui.computed(function(): number
									return if new_chat() then 560 else 640
								end), DOCK),
								composer("Ask anything, @ to mention…", new_chat),
							},
						},
					}
					return ui.column {
						gap = "$space.4",
						w_full = true,
						h_full = true,
						row(
							ds.Segmented {
								value = compact,
								options = { { value = true, label = "Compact" }, { value = false, label = "Regular" } },
							},
							ds.Segmented {
								value = collapsed,
								options = { { value = false, label = "Open" }, { value = true, label = "Collapsed" } },
							},
							ds.Segmented {
								value = side_mode,
								options = { { value = "rail", label = "Rail" }, { value = "hidden", label = "Hidden" } },
							},
							ds.Segmented {
								value = many,
								options = { { value = false, label = "Few" }, { value = true, label = "Many" } },
							}
						),
						row(
							ds.Segmented {
								value = wallpaper,
								options = {
									{ value = "none", label = "None" },
									{ value = "violet-dusk", label = "Dusk" },
									{ value = "aurora", label = "Aurora" },
									{ value = "blossom", label = "Blossom" },
								},
							},
							ds.Segmented {
								value = effect,
								options = {
									{ value = "none", label = "None" },
									{ value = "dither", label = "Dither" },
									{ value = "ascii", label = "ASCII" },
									{ value = "halftone", label = "Halftone" },
									{ value = "scanlines", label = "Scanlines" },
								},
							},
							ds.Segmented {
								value = faded,
								options = { { value = true, label = "Faded" }, { value = false, label = "Full" } },
							}
						),
						row(
							ds.Segmented {
								value = intensity,
								options = {
									{ value = "subtle", label = "Subtle" },
									{ value = "medium", label = "Medium" },
									{ value = "strong", label = "Strong" },
								},
							},
							ds.Segmented {
								value = density,
								options = {
									{ value = "sparse", label = "Sparse" },
									{ value = "medium", label = "Medium" },
									{ value = "dense", label = "Dense" },
								},
							}
						),
						ui.column {
							w_full = true,
							grow = 1,
							min_h = 0,
							rounded = "$radius.xl",
							overflow = "hidden",
							border = 1,
							border_color = "$border.subtle",
							relative = true,
							ui.row {
								grow = 1,
								min_h = 0,
								ui.div { h_full = true, sidebar(false) },
								pane,
							},
							ui.div {
								absolute = true,
								left = ds.island.metrics().inset,
								bottom = ds.island.metrics().inset,
								ui.show(function(): boolean
									return side_mode:get() == "rail"
								end, sidebar(true)),
							},
							ui.div {
								absolute = true,
								left = 0,
								right = 0,
								top = 0,
								pointer_events = "none",
								ds.TitleBar {
									collapsed = collapsed,
									lights = true,
									island = function(): boolean
										return collapsed:get() and new_chat() and wallpaper:get() ~= "none"
									end,
									can_back = function(): boolean
										return router.can_back:get()
									end,
									can_forward = function(): boolean
										return router.can_forward:get()
									end,
									on_back = router.back,
									on_forward = router.forward,
									actions = ui.show(function(): boolean
										return not new_chat()
									end, ds.IconButton {
										icon = "folder-with-files",
										label = "Files",
										tooltip_side = "bottom",
										w = ds.island.metrics().control,
										h = ds.island.metrics().control,
										lit = demo_files,
										on_click = function()
											demo_files:set(not demo_files:peek())
										end,
									}),
								},
							},
						},
					}
				end,
			},
		},
	},
	-- (Trial: Zimmer's faces on the Orchestrators, to iterate on them here.)
	{
		title = "Faces",
		pages = { require("@demos/orch_faces") :: Page },
	},
	{
		title = "Commands",
		pages = { context_menu_page :: Page, command_palette_page :: Page },
	},
	{
		title = "Conversation",
		pages = {
			transcript_page :: Page,
			(function(): Page
				local ok, result = pcall(function()
					return require("@demos/session_lanes")
				end)
				if ok then
					return result
				end
				return {
					id = "session-lanes",
					title = "Session lanes",
					about = "This page didn't load.",
					demo = function()
						return ui.text { tostring(result), literal = true, wrap = true, font = "$font.mono", text_size = "$font.size.sm", color = "$danger" }
					end,
				}
			end)(),
			(function(): Page
				local ok, result = pcall(function()
					return require("@demos/math")
				end)
				if ok then
					return result
				end
				return {
					id = "math",
					title = "Math",
					about = "This page didn't load.",
					demo = function()
						return ui.text { tostring(result), literal = true, wrap = true, font = "$font.mono", text_size = "$font.size.sm", color = "$danger" }
					end,
				}
			end)(),
		},
	},
	{
		title = "Code",
		pages = { syntax_page :: Page, files_page :: Page, code_editor_page :: Page },
	},
	{
		title = "Containers",
		pages = {
			{
				id = "browser",
				title = "Browser",
				about = "The panel's browser tab: the address bar, a page, and annotation mode (the cursor, ⌘⇧I), whose picks are chips in the composer and numbered marks on the page.",
				fill = true,
				demo = function()
					local ok, built = pcall(function(): Node
						local Browser = require("@app/screens/panel/browser")
						local state = require("@app/screens/panel/state")
						local Cargo = require("@ds/composer_cargo")
						local Annotation = require("@ds/annotation")
						local key = "project:gallery-browser"
						local tabs = state.of(key).tabs
						local tab = if #tabs > 0 then tabs[1].id else state.open(key, "browser", { url = "https://example.com" })
						local function pick(index: number, element: string, text: string, note: string?): { [string]: any }
							local chip = Annotation.chip({
								index = index,
								url = "https://example.com/",
								title = "Example Domain",
								element = element,
								selector = element,
								path = { "body" },
								role = "",
								name = "",
								text = text,
								html = `<{element}>{text}</{element}>`,
								rect = { 395, 166, 416, 77 },
								viewport = { 1205, 598 },
								styles = {},
							}, `gallery-pick-{index}`)
							chip.note = note
							return chip
						end
						local items = ui.state("gallery_browser_picks", {
							pick(1, "h1", "Example Domain"),
							pick(2, "p", "This domain is for use in documentation examples without needing permission."),
							pick(3, "p.more", "", "tighten this copy"),
						} :: { any })
						return ui.column {
							w_full = true,
							grow = 1,
							min_h = 0,
							gap = "$space.3",
							ui.column {
								w_full = true,
								grow = 1,
								min_h = 0,
								rounded = "$radius.xl",
								border = 1,
								border_color = "$border",
								overflow = "hidden",
								Browser.Browser { key = key, tab = tab, w_full = true, grow = 1, min_h = 0 },
							},
							block("Chips, as the composer carries them", Cargo.Strip {
								items = items,
								on_remove = function(id: string)
									local left = {}
									for _, it in items:peek() do
										if it.id ~= id then
											table.insert(left, it)
										end
									end
									items:set(left)
								end,
							}),
						}
					end)
					if ok then
						return built
					end
					return ds.Text { `The browser page didn't load: {built}`, style = "caption", tone = "danger" }
				end,
			},
			{
				id = "surfaces",
				title = "Surfaces",
				about = "What content sits in when it doesn't sit straight on the window.",
				demo = function()
					local function sample(kind: ds.SurfaceKind, label: string): Node
						return ds.Surface {
							kind = kind,
							w = 140,
							h = 88,
							p = "$space.3",
							ds.Text { label, style = "caption" },
						}
					end
					-- Under the pointer and pressed: the wash every kind takes
					-- once it's clicked (`interactive`, or an `on_click`).
					local function live(kind: ds.SurfaceKind, label: string): Node
						return ds.Surface {
							kind = kind,
							interactive = true,
							w = 140,
							h = 88,
							p = "$space.3",
							ds.Text { label, style = "caption" },
							ds.Text { "Hover, press", style = "caption", tone = "tertiary" },
						}
					end
					local flat: { Child } = {}
					for _, name in { "A flat row", "Under the pointer, a wash", "No edge, no lift" } do
						table.insert(
							flat,
							ds.Surface {
								depth = "flat",
								interactive = true,
								w = 240,
								h = 28,
								px = "$space.3",
								justify = "center",
								ds.Text { name, style = "caption" },
							}
						)
					end
					return ui.column {
						gap = "$space.6",
						items = "start",
						block(
							"Kinds",
							row(
								sample("plain", "Plain"),
								sample("raised", "Raised"),
								sample("sunken", "Sunken"),
								sample("overlay", "Overlay")
							)
						),
						block("Interactive", row(live("plain", "Plain"), live("raised", "Raised"), live("sunken", "Sunken"))),
						block("Flat, as the app's rows", ui.column { gap = "$zeron.space.hair", table.unpack(flat) }),
					}
				end,
			},
			{
				id = "selection",
				title = "Selection",
				about = "A wash on hover; selected, its own fill and ring.",
				demo = function()
					local cards: { Node } = {}
					for i = 1, 3 do
						table.insert(
							cards,
							ds.Surface {
								selected = function()
									return picked:get() == i
								end,
								on_click = function()
									picked:set(i)
								end,
								w = 140,
								p = "$space.3",
								gap = "$space.1",
								ds.Text { `Option {i}`, style = "heading" },
								ds.Text {
									function()
										return if picked:get() == i then "Selected" else "Hover me"
									end,
									style = "caption",
									tone = "secondary",
								},
							}
						)
					end
					-- Flat: the one form the app's rows take (sidebar, list
					-- and session rows), the shared wash alone.
					local rows: { Child } = {}
					for i, name in { "Inbox", "Today", "Archived" } do
						table.insert(
							rows,
							ds.Surface {
								depth = "flat",
								selected = function()
									return picked:get() == i
								end,
								on_click = function()
									picked:set(i)
								end,
								w = 240,
								h = 28,
								px = "$space.3",
								justify = "center",
								label = name,
								ds.Text { name, style = "caption" },
							}
						)
					end
					return ui.column {
						gap = "$space.6",
						items = "start",
						block("Options, raised", row(table.unpack(cards))),
						block("Rows, flat", ui.column { gap = "$zeron.space.hair", table.unpack(rows) }),
					}
				end,
			},
		},
	},
	{
		title = "Brand",
		pages = {
			{
				id = "card",
				title = "Member card",
				about = "A member's card: their number, a sky in characters, their badges. Move the pointer over one.",
				demo = function()
					local function scene(slug: string, back: string, ...: string): { ds.CardLayer }
						if slug == "salt-flats" then
							return ds.CardScenes.layers(14)
						end
						local layers: { ds.CardLayer } = { { src = `assets/cards/{slug}/{back}.webp`, depth = 0 } }
						for i, name in { ... } do
							table.insert(layers, { src = `assets/cards/{slug}/{name}.webp`, depth = i })
						end
						return layers
					end
					local function seeded(): Node
						local id = ui.persist("card_seed_demo", "user_mara")
						local STORED = 20
						return block(
							"From a seed",
							ui.row {
								gap = "$space.6",
								items = "start",
								flex_wrap = true,
								ui.column {
									w = 320,
									gap = "$space.3",
									ds.TextField { value = id, label = "Seed", placeholder = "A member's id", w_full = true },
									ds.Text {
										function(): string
											local c = ds.CardSeed.pick(id:get(), STORED)
											return `Scene {c.scene + 1} of the {STORED} stored with them ({ds.CardScenes.COUNT} today), {ds.CardScenes.slug(c.scene)} · {c.holo} · sky {c.sky}`
										end,
										style = "caption",
										tone = "secondary",
										wrap = true,
									},
								},
								ds.MemberCard { number = 1378, name = "Mara", since = "Oct 30, 2026", seed = id, scenes = STORED },
							}
						)
					end
					return ui.column {
						gap = "$space.6",
						seeded(),
						row(
						ds.MemberCard {
							number = 4182,
							name = "Graham",
							tagline = "Methodical big shot",
							since = "Oct 4, 2023",
							layers = scene("violet-dusk", "sky", "far", "near"),
							art_number = 1,
							art_title = "VIOLET DUSK",
							finish = "VELVET ASCENT",
							holo = "aurora",
							badges = {
								{ label = "Cohort 01", glyph = "#", style = "foil" },
								{ label = "First 500", glyph = "@", style = "ink" },
								{ label = "Beta", style = "outline" },
							},
						},
						ds.MemberCard {
							number = 117,
							name = "Ada",
							tagline = "Ships at dawn",
							since = "Jan 12, 2024",
							layers = scene("aurora", "sky", "far", "near"),
							art_number = 2,
							art_title = "AURORA",
							finish = "POLAR WHISPER",
							holo = "secret",
							badges = { { label = "Early access", style = "ink" } },
						},
						ds.MemberCard {
							number = 51,
							name = "Lin",
							tagline = "Night owl",
							since = "Mar 3, 2024",
							layers = scene("dunes", "sky", "detail", "far", "near"),
							art_number = 5,
							art_title = "MOON DUNES",
							finish = "SILKEN DRIFT",
							holo = "starlight",
						},
						ds.MemberCard {
							number = 2,
							name = "Mara",
							tagline = "Founder",
							since = "Jun 1, 2023",
							layers = scene("blossom", "sky", "far", "near", "detail"),
							art_number = 3,
							art_title = "BLOSSOM",
							finish = "PETAL REVERIE",
							holo = "glyph",
							badges = {
								{ label = "Founder", glyph = "@", style = "foil" },
								{ label = "Year 3", style = "ink" },
								{ label = "Core team", style = "outline" },
							},
						},
						ds.MemberCard {
							number = 990,
							name = "Mia",
							tagline = "Quietly prolific",
							since = "Aug 19, 2024",
							layers = scene("lighthouse", "sky", "far", "near"),
							art_number = 4,
							art_title = "LIGHTHOUSE",
							finish = "PEARL BEACON",
							holo = "reverse",
							badges = {
								{ label = "Year 1", style = "outline" },
								{ label = "Invited", style = "ink" },
							},
						},
						ds.MemberCard {
							number = 233,
							name = "Theo",
							tagline = "Reads every diff",
							since = "Feb 2, 2024",
							layers = scene("canyon", "back", "mid", "near", "detail"),
							art_number = 6,
							art_title = "CANYON",
							finish = "AMBER ECHO",
							holo = "aurora",
							badges = { { label = "Cohort 02", glyph = "#", style = "foil" }, { label = "Beta", style = "outline" } },
						},
						ds.MemberCard {
							number = 1408,
							name = "Noor",
							tagline = "Ships quietly",
							since = "Apr 9, 2024",
							layers = scene("ravine", "back", "mid", "near", "detail"),
							art_number = 7,
							art_title = "RAVINE",
							finish = "JADE WHISPER",
							holo = "glyph",
							badges = { { label = "Year 1", style = "ink" } },
						},
						ds.MemberCard {
							number = 77,
							name = "Kai",
							tagline = "Always in the terminal",
							since = "Nov 20, 2023",
							layers = scene("forest", "back", "mid", "near", "detail"),
							art_number = 8,
							art_title = "FOREST",
							finish = "GILDED HUSH",
							holo = "starlight",
							badges = { { label = "First 500", glyph = "@", style = "ink" }, { label = "Year 2", style = "outline" } },
						},
						ds.MemberCard {
							number = 3021,
							name = "Iris",
							tagline = "Calm under deadlines",
							since = "Jul 7, 2024",
							layers = scene("bamboo", "back", "mid", "near", "detail"),
							art_number = 9,
							art_title = "BAMBOO",
							finish = "EMERALD STILLNESS",
							holo = "secret",
							badges = { { label = "Invited", style = "outline" } },
						},
						ds.MemberCard {
							number = 512,
							name = "Juno",
							tagline = "Deep work",
							since = "Dec 1, 2023",
							layers = scene("kelp", "back", "mid", "near", "detail"),
							art_number = 10,
							art_title = "KELP",
							finish = "TIDAL REVERIE",
							holo = "reverse",
							badges = { { label = "Early access", style = "foil" }, { label = "Year 2", style = "ink" } },
						},
						ds.MemberCard {
							number = 811,
							name = "Sage",
							since = "Oct 30, 2026",
							layers = scene("lotus", "back", "far", "near"),
							art_number = 11,
							art_title = "LOTUS",
							finish = "OPAL STILLNESS",
							holo = "glyph",
						},
						ds.MemberCard {
							number = 884,
							name = "Luca",
							since = "Oct 30, 2026",
							layers = scene("icebergs", "back", "far", "near"),
							art_number = 12,
							art_title = "ICEBERGS",
							finish = "GLACIAL PRISM",
							holo = "secret",
						},
						ds.MemberCard {
							number = 957,
							name = "Ari",
							since = "Oct 30, 2026",
							layers = scene("wheat", "back", "far", "near"),
							art_number = 13,
							art_title = "WHEAT",
							finish = "HONEY CADENCE",
							holo = "reverse",
						},
						ds.MemberCard {
							number = 1030,
							name = "Ember",
							since = "Oct 30, 2026",
							layers = scene("volcano", "back", "far", "near"),
							art_number = 14,
							art_title = "CALDERA",
							finish = "EMBER VEIL",
							holo = "aurora",
						},
						ds.MemberCard {
							number = 1103,
							name = "Rose",
							since = "Oct 30, 2026",
							layers = scene("salt-flats", "back", "far", "near"),
							art_number = 15,
							art_title = "SALT BLOOM",
							finish = "ROSE MIRAGE",
							holo = "starlight",
						},
						ds.MemberCard {
							number = 1176,
							name = "Ren",
							since = "Oct 30, 2026",
							layers = scene("terraces", "back", "far", "near"),
							art_number = 16,
							art_title = "RICE TERRACES",
							finish = "VERDANT RHYTHM",
							holo = "glyph",
						},
						ds.MemberCard {
							number = 1249,
							name = "Vera",
							since = "Oct 30, 2026",
							layers = scene("crystals", "back", "far", "near"),
							art_number = 17,
							art_title = "CRYSTAL HOLLOW",
							finish = "AMETHYST CHIME",
							holo = "secret",
						},
						ds.MemberCard {
							number = 1322,
							name = "Cove",
							since = "Oct 30, 2026",
							layers = scene("surf", "back", "far", "near"),
							art_number = 18,
							art_title = "SEA GLASS",
							finish = "FOAM ARABESQUE",
							holo = "reverse",
						},
						ds.MemberCard {
							number = 1395,
							name = "Sol",
							since = "Oct 30, 2026",
							layers = scene("mycelium", "back", "far", "near"),
							art_number = 19,
							art_title = "MYCELIUM",
							finish = "LUMEN HUSH",
							holo = "aurora",
						},
						ds.MemberCard {
							number = 1468,
							name = "Nova",
							since = "Oct 30, 2026",
							layers = scene("saturnine", "back", "far", "near", "detail"),
							art_number = 20,
							art_title = "RINGED SILENCE",
							finish = "CELESTIAL LILT",
							holo = "starlight",
						},
						ds.MemberCard {
							number = 1541,
							name = "Nox",
							since = "Oct 30, 2026",
							layers = scene("black-hole", "back", "far", "near"),
							art_number = 21,
							art_title = "BLACK HOLE",
							finish = "EVENTIDE HALO",
							holo = "glyph",
						},
						ds.MemberCard {
							number = 1614,
							name = "Aster",
							since = "Oct 30, 2026",
							layers = scene("ruins", "back", "far", "near"),
							art_number = 22,
							art_title = "LOST COURT",
							finish = "MOSS REMEMBRANCE",
							holo = "secret",
						},
						ds.MemberCard {
							number = 1687,
							name = "Jun",
							since = "Oct 30, 2026",
							layers = scene("tram", "back", "far", "near"),
							art_number = 23,
							art_title = "SUMMER TRAM",
							finish = "SUMMER CURRENT",
							holo = "reverse",
						},
						ds.MemberCard {
							number = 1760,
							name = "Mira",
							since = "Oct 30, 2026",
							layers = scene("rooftops", "back", "far", "near"),
							art_number = 24,
							art_title = "ROOFTOPS",
							finish = "TERRACOTTA HUSH",
							holo = "aurora",
						},
						ds.MemberCard {
							number = 1833,
							name = "Rowan",
							since = "Oct 30, 2026",
							layers = scene("aqueduct", "back", "far", "near"),
							art_number = 25,
							art_title = "STONE SPAN",
							finish = "PEARL PASSAGE",
							holo = "starlight",
						},
						ds.MemberCard {
							number = 1906,
							name = "Lumi",
							since = "Oct 30, 2026",
							layers = scene("station", "back", "far", "near"),
							art_number = 26,
							art_title = "LAST STATION",
							finish = "LANTERN INTERLUDE",
							holo = "glyph",
						}
						),
					}
				end,
			},
			{
				id = "marks",
				title = "Marks",
				about = "The agents Zeron runs, each on its tile.",
				demo = function()
					return block(
						"Marks",
						row(
							ds.Mark { name = "claude" },
							ds.Mark { name = "openai" },
							ds.Mark { name = "cursor" },
							ds.Mark { name = "grok" },
							ds.Mark { name = "opencode" },
							ds.Mark { name = "antigravity" }
						),
						-- The sizes the app draws: a bare mark beside text (14, 16), a
						-- tile in a row (32) and on a card (48).
						row(
							ds.Mark { name = "claude", size = 14, bare = true },
							ds.Mark { name = "claude", size = 16, bare = true },
							ds.Mark { name = "claude", size = 32 },
							ds.Mark { name = "claude", size = 48 }
						)
					)
				end,
			},
		},
	},
	{
		title = "Progress",
		pages = {
			{
				id = "steps",
				title = "Steps",
				about = "Where a flow is: a dot per step, the current one drawn out.",
				demo = function()
					return block(
						"Steps",
						ds.Steps { count = 4, current = picked },
						row(
							ds.Button {
								"Back",
								tone = "ghost",
								size = "sm",
								on_click = function()
									picked:set(math.max(1, picked:peek() - 1))
								end,
							},
							ds.Button {
								"Next",
								tone = "secondary",
								size = "sm",
								on_click = function()
									picked:set(math.min(4, picked:peek() + 1))
								end,
							}
						)
					)
				end,
			},
			{
				id = "statuses",
				title = "Statuses",
				about = "What an agent is doing: a glyph and a name in a chat's header, a dot in a list.",
				demo = function()
					local started = os.time() - 47
					local header: { Node } = {}
					local HEADER_KINDS: { ds.StatusKind } = { "working", "waiting", "input", "approval", "failed", "limited", "done", "plan", "connecting" }
					for _, kind in HEADER_KINDS do
						table.insert(header, ds.Status { kind = kind, since = if kind == "working" then started else nil })
					end
					local sessions: { { kind: ds.StatusKind, title: string } } = {
						{ kind = "approval", title = "Ship the release notes" },
						{ kind = "input", title = "Which branch should this rebase onto?" },
						{ kind = "working", title = "Port the effort slider to Android" },
						{ kind = "connecting", title = "Fix the flaky local_first test" },
						{ kind = "waiting", title = "Wait for CI on the edge worker" },
						{ kind = "plan", title = "Plan the composer rewrite" },
						{ kind = "done", title = "Rename the presence room" },
					}
					-- The sidebar's own rows (ds/session_row), each in its state,
					-- so what the page shows is what the app draws.
					local SessionRow = require("@ds/session_row")
					local rows: { Node } = {}
					for i, s in sessions do
						local session = { id = `status-{i}`, title = s.title, status = s.kind, agent = "claude" }
						table.insert(
							rows,
							ui.div {
								w = 300,
								SessionRow.Row {
									cur = function(): any
										return session
									end,
									on_click = function() end,
								},
							}
						)
					end
					local tags: { Node } = {}
					local glyphs: { Node } = {}
					local TAG_KINDS: { ds.StatusKind } = { "approval", "input", "working", "connecting", "waiting", "plan", "done", "failed", "limited" }
					for _, kind in TAG_KINDS do
						table.insert(tags, ds.StatusTag { kind = kind })
					end
					local GLYPH_KINDS: { ds.StatusKind } = { "working", "input", "approval", "failed", "done" }
					for _, kind in GLYPH_KINDS do
						table.insert(glyphs, ds.StatusIcon { kind = kind, size = 20 })
					end
					return ui.column {
						gap = "$space.6",
						block("In a chat's header", ui.column { gap = "$space.3", table.unpack(header) }),
						block("In a list", ui.column { gap = "$zeron.list.gap", table.unpack(rows) }),
						block("With their names", row(table.unpack(tags))),
						block("Glyphs", row(table.unpack(glyphs))),
					}
				end,
			},
		},
	},
}

-- Orchestration's pieces, while Orchestrators is on (its demos: `demos`,
-- the Control room's and an orchestrator page's; `demo_board`, `demo_crew`,
-- `demo_reports`, `demo_live`): each loaded on its own so a slip there
-- shows in its place. Their groups go where they stood, before Commands and
-- before Containers.
if plugins.peek("orchestrators") then
	local orch: any = require("@app/builtin/orchestrators")
	local function failed(id: string, title: string, why: any): Page
		return {
			id = id,
			title = title,
			about = "This page didn't load.",
			demo = function()
				return ui.text { tostring(why), literal = true, wrap = true, font = "$font.mono", text_size = "$font.size.sm", color = "$danger" }
			end,
		} :: any
	end
	local function before(title: string, g: Group)
		for i, other in GROUPS do
			if other.title == title then
				table.insert(GROUPS, i, g)
				return
			end
		end
		table.insert(GROUPS, g)
	end
	local pieces: { Page } = {}
	for _, part in { "demo_board", "demo_crew", "demo_reports", "demo_live" } do
		local ok, result = pcall(function(): any
			return orch[part]
		end)
		table.insert(pieces, if ok then result else failed(part, part, result))
	end
	before("Commands", { title = "Orchestration", pages = pieces } :: any)
	local ok, result = pcall(function(): any
		return orch.demos
	end)
	local demos: { Page } = if ok then result else { failed("orch-hue", "Orchestration", result) }
	before("Containers", { title = "Orchestration", pages = demos } :: any)
	-- Their pages in the styleguide's Orchestration chapter (styleguide/chapters).
	for _, part in styleguide_chapters do
		for _, chapter in part.chapters do
			if chapter.id == "orchestration" then
				for _, list in { pieces, demos } do
					for _, p in list do
						table.insert(chapter.pages, (p :: any).id)
					end
				end
			end
		end
	end
end

for i, p in styleguide_pages :: any do
	table.insert(GROUPS[1].pages, i, p)
end
for _, extra in { patterns_groups, primitives_groups } do
	for _, g in extra :: { Group } do
		table.insert(GROUPS, g)
	end
end
local PAGES: { [string]: Page } = {}
local ROUTES: { [string]: string } = {}
for _, group in GROUPS do
	for _, p in group.pages do
		PAGES[p.id] = p
		ROUTES[p.id] = `/{p.id}`
	end
end
ROUTES.sidebar_session = "/sidebar/session/:id"
router = ui.router {
	routes = ROUTES,
	initial = ROUTES[page:peek()] or "/buttons",
	scheme = "zeron-gallery",
}
ui.effect(function()
	local id = page_of(router.route:get().name)
	if page:peek() ~= id then
		page:set(id)
	end
	styleguide_nav.reveal(id)
end)
ui.effect(function()
	local id = page:get()
	if PAGES[id] and page_of(router.route:peek().name) ~= id then
		router.navigate(id)
	end
end)

-- The sidebar: a card under the top bar, as Zeron's (ds/sidebar `card`):
-- its own wash over the window's glass, frosted; the page's fill, opaque.
-- Its content stands at its width as its edge folds over it, fading a
-- little (ds/motion `content`), so nothing in it moves.
local function nav(): Node
	local contents = {
		pages = PAGES,
		shown = on_page,
		go = function(id: string)
			router.navigate(id)
		end,
	}
	local items = styleguide_nav.rows(contents :: any)
	local body_el: any = nil
	local folded_was = collapsed:peek()
	ui.effect(function()
		local folded = collapsed:get()
		if folded ~= folded_was then
			folded_was = folded
			if body_el then
				anime.animate(body_el :: Element, motion.content(not folded))
			end
		end
	end)
	return ui.div {
		id = "styleguide-sidebar",
		w = function(): number
			return nav_w:get()
		end,
		h_full = true,
		shrink = 0,
		overflow = "hidden",
		relative = true,
		hidden = function(): boolean
			return collapsed:get() and nav_w:get() <= 0
		end,
		ui.column {
			absolute = true,
			left = GAP,
			top = TOP,
			bottom = FOOT,
			w = function(): number
				return sidebar_w:get() - GAP
			end,
			rounded = "$zeron.inset.radius",
			overflow = "hidden",
			bg = ds.material.pick("$zeron.sidebar.tint", "$zeron.sidebar.solid"),
			on_mount = function(el: Element)
				body_el = el
				anime.animate(el, motion.content(not collapsed:peek(), true))
			end,
			ui.div { w_full = true, px = "$space.2", pt = "$space.2", pb = "$space.1", shrink = 0, styleguide_nav.find(contents :: any) },
			-- The pages scroll when they run past the card, each end fading
			-- only while there is more that way.
			ui.scroll {
				w_full = true,
				grow = 1,
				min_h = 0,
				fade = { 12, 12 },
				fade_overflow = true,
				ui.column { w_full = true, px = "$space.2", pb = "$space.2", gap = "$zeron.list.gap", table.unpack(items) },
			},
		},
	}
end

-- The sidebar's edge: in the gap beside its card, dragged, it resizes the
-- sidebar (and so the page); the gap lights under the pointer and while
-- it's held, as Zeron's does.
local function edge(): Node
	local from_x, from_w = 0, 0
	local dragging = ui.state("edge_dragging", false)
	local over = ui.state("edge_over", false)
	return ui.show(
		function()
			return not collapsed:get()
		end,
		ui.div {
			absolute = true,
			top = TOP,
			bottom = FOOT,
			w = GAP + 4,
			left = function()
				return nav_w:get() - 2
			end,
			cursor = "col_resize",
			label = "Resize sidebar",
			on_hover = function(inside: boolean)
				over:set(inside)
			end,
			on_press = function(e)
				from_x, from_w = e.x, sidebar_w:peek()
				dragging:set(true)
			end,
			on_pointer_move = function(e)
				if not dragging:peek() then
					return
				end
				local most = math.clamp((root.width or 1000) - PAGE_MIN, SIDEBAR_MIN, SIDEBAR_MAX)
				local w = math.clamp(from_w + e.x - from_x, SIDEBAR_MIN, most)
				sidebar_w:set(w)
				nav_w:set(w)
			end,
			on_release = function()
				dragging:set(false)
			end,
			ui.div {
				absolute = true,
				left = 2,
				top = 0,
				bottom = 0,
				w = GAP,
				rounded = "$radius.full",
				pointer_events = "none",
				bg = "$border.strong",
				opacity = function(): number
					return if over:get() or dragging:get() then 1 else 0
				end,
			},
		}
	)
end

-- The top bar: Zeron's (ds/title_bar), the sidebar's toggle and back and
-- forward beside the window's buttons, how the workbench shows at its other
-- end; the page's place on its line, past the controls.
local function top_bar(): Node
	return ui.div {
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		pointer_events = "none",
		ds.TitleBar {
			collapsed = collapsed,
			on_toggle = function()
				show_sidebar(collapsed:peek())
			end,
			can_back = function(): boolean
				return router.can_back:get()
			end,
			can_forward = function(): boolean
				return router.can_forward:get()
			end,
			on_back = router.back,
			on_forward = router.forward,
			island = function(): boolean
				return false
			end,
			actions_width = bar_actions_w,
			actions = ui.row {
				gap = "$space.2",
				items = "center",
				ds.Segmented {
					value = dark,
					label = "Theme",
					options = { { value = false, label = "Light" }, { value = true, label = "Dark" } },
				},
				ds.Segmented {
					value = frosted,
					label = "Window",
					options = { { value = true, label = "Frosted" }, { value = false, label = "Opaque" } },
				},
			},
		},
	}
end

-- Where the page is, on the top bar's line as Zeron puts an open chat's
-- title (`zeron.title`): over the page's card, past the bar's controls.
local function where(): Node
	return ui.row {
		absolute = true,
		top = 0,
		-- (Centred on the bar's line, as its controls are.)
		h = function(): number
			return ds.TitleBar.middle() * 2
		end,
		left = function(): number
			return math.max(nav_w:get() + GAP + 12, ds.TitleBar.controls_end())
		end,
		-- (Short of the bar's switches: Theme and Window.)
		right = function(): number
			return ds.TitleBar.actions_right() + bar_actions_w:get() + 12
		end,
		items = "center",
		pointer_events = "none",
		-- (Body's emphasis, md medium; past the room, it fades, never "…".)
		ds.FadeText {
			function()
				local id = page_of(router.route:get().name)
				local chapter = styleguide_nav.chapter_of(id)
				return if chapter then `{chapter} / {PAGES[id].title}` else PAGES[id].title
			end,
			text_size = "$font.size.md",
			line_height = "$font.line.md",
			weight = "$font.weight.medium",
			color = "$zeron.title",
			min_w = 0,
		},
	}
end

local function feet(): { Node }
	local out: { Node } = {}
	for id, p in PAGES do
		local foot = p.foot
		if foot then
			table.insert(
				out,
				ui.show(
					function()
						return on_page(id)
					end,
					ui.div {
						absolute = true,
						left = 32,
						right = 32,
						bottom = 8,
						foot(),
					}
				)
			)
		end
	end
	return out
end

-- Whether a page fills the window rather than scrolling in it: a `fill`
-- page, unless it has state grids, which go above its examples (then held
-- in a room this tall).
local EXAMPLES_ROOM = 640
local function fills(p: Page): boolean
	return p.fill == true and styleguide_states[p.id] == nil
end

-- Each page as its route shows it: what it is for, its examples, rising in
-- as it comes.
local views: { [string]: () -> Node } = {}
for id, p in PAGES do
	views[id] = function(): Node
		local fill = fills(p)
		-- Its state grids, if it has them (styleguide/states).
		local grids = if styleguide_states[id] then styleguide_states[id]() else nil
		local body: { [any]: any } = {
			id = "page-body",
			w_full = true,
			max_w = if fill then nil else MEASURE,
			h_full = if fill then true else nil,
			px = if fill then "$space.5" else "$space.7",
			pt = if fill then "$space.5" else "$space.7",
			pb = if fill then "$space.5" else "$space.8",
			gap = "$space.7",
			opacity = 0,
			on_mount = function(el)
				anime.animate(el, motion.timed({ opacity = { 0, 1 }, y = { 6, 0 } }, "slow", "enter") :: ElementParams)
			end,
			-- A board draws its own header; a page in its room says what it is
			-- for in a line; any other wears the styleguide's.
			if p.board
				then nil
				elseif fill then ds.Text { p.about, tone = "secondary", wrap = true }
				else styleguide_board.Header { title = p.title, lede = p.about, source = p.source },
			if fill then ui.column { w_full = true, grow = 1, min_h = 0, p.demo() } else nil,
			if grids and #grids > 0
				then styleguide_board.Section {
					title = "States",
					description = "Every face it has, side by side: the hover and pressed ones held for the page.",
					table.unpack(grids),
				}
				else nil,
			if fill then nil
				elseif grids and #grids > 0 then styleguide_board.Section {
					title = "Examples",
					-- A page made to fill the window keeps a room of its own.
					if p.fill then ui.column { w_full = true, h = EXAMPLES_ROOM, p.demo() } else p.demo(),
				}
				else p.demo(),
		}
		if fill then
			return ui.column(body)
		end
		-- Centred in its card, at most the measure wide.
		return ui.column { w_full = true, items = "center", ui.column(body) }
	end
end

local function content(): Node
	local function navigate(e)
		if e.direction == "back" then
			router.back()
		else
			router.forward()
		end
	end
	return ui.presence(function(): string
		return page_of(router.route:get().name)
	end, function(id: string): Node
		if fills(PAGES[id]) then
			return ui.column { w_full = true, h_full = true, on_navigate = navigate, views[id]() }
		end
		-- The page scrolls in its card, fading at the card's top and foot
		-- only while there is more that way.
		return ui.scroll {
			w_full = true,
			h_full = true,
			fade = { FADE, FADE },
			fade_overflow = true,
			on_navigate = navigate,
			views[id](),
		}
	end, { w_full = true, h_full = true })
end

local EDGE_PROJECTS: { Dropdown.Item } = {
	{ value = "tidepool", label = "tidepool" },
	{ value = "comet-native", label = "comet-native" },
	{ value = "zgx", label = "zgx" },
	{ value = "zui", label = "zui" },
	{ value = "landing", label = "landing" },
}

return ui.overlay {
	id = "gallery",
	ref = root,
	w_full = true,
	h_full = true,
	theme = function()
		return if dark:get() then "zeron-dark" else "zeron-light"
	end,
	-- The window's glass, or (opaque) its colour: the shell's.
	bg = motion.tween(frosted, motion.timed({ from = "$zeron.window", to = "$background" }, "page", "enter")),
	-- What the window wears over its theme, as the app's shell does
	-- (ds.look): the accent, the fonts.
	ui.overlay {
		w_full = true,
		h_full = true,
		theme = function()
			return ds.look.window_theme()
		end,
		-- The top bar's strip: it moves the window.
		ui.div { absolute = true, left = 0, right = 0, top = 0, h = TOP, window_drag = true },
		ui.row {
			w_full = true,
			h_full = true,
			nav(),
			-- The page: a card under the top bar, the window's gap round it.
			ui.div {
				grow = 1,
				min_w = 0,
				h_full = true,
				pt = ui.raw(TOP, "under the top bar"),
				pb = ui.raw(FOOT, "the window's foot"),
				pr = ui.raw(GAP, "the window's gap"),
				pl = ui.raw(GAP, "the window's gap"),
				ui.overlay {
					id = "page-card",
					w_full = true,
					h_full = true,
					rounded = "$zeron.inset.radius",
					bg = "$zeron.inset.bg",
					border = 1,
					border_color = "$zeron.inset.edge",
					overflow = "hidden",
					content(),
					feet(),
				},
			},
		},
		where(),
		edge(),
		top_bar(),
		-- On the dropdown page: one at the window's bottom-right corner, opening
		-- down, so its panel goes past the window (zgx draws popups past it on
		-- macOS; with too little room below, as over the Dock, it flips up).
		ui.show(
			function()
				return on_page("dropdown")
			end,
			ui.div {
				absolute = true,
				-- (Insets take points, not spacing tokens.)
				right = 16,
				bottom = 12,
				ds.Dropdown {
					value = project,
					label = "Project at the window's edge",
					icon = "folder",
					placeholder = "No project",
					search = "Search projects…",
					placement = { side = "bottom", align = "end", offset = 6 },
					items = EDGE_PROJECTS,
					actions = { { label = "New project", icon = "plus" } },
				},
			}
		),
	}
}
