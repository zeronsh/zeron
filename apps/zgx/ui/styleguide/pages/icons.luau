-- Foundations · Icons: every glyph of ds/icon, read from the module that
-- draws them (a new icon shows here by itself, under "Not sorted yet"), by
-- family, with a filter and its name a press away; the glyphs drawn in code
-- because they move; the sizes they're drawn at, their ink, their stroke,
-- and the files' own set.
local ds = require("@ds")
local board = require("@styleguide/doc/board")
local specimen = require("@styleguide/doc/specimen")
local control = require("@ds/control")
local FileIcon = require("@ds/file_icons")
local icon_sizes = require("@ds/icon_sizes")
local SVGS = require("@ds/icon_svgs") :: { [string]: string }
local AgentLoader = require("@ds/agent_loader")
local VoiceWave = require("@ds/voice_wave").VoiceWave
local context_usage = require("@ds/context_usage")
local composer_cargo = require("@ds/composer_cargo")
local composer_dock = require("@ds/composer_dock")
local git = require("@ds/git")

type Family = { title: string, about: string, names: { string } }

local FAMILIES: { Family } = {
	{
		title = "Arrows and moving",
		about = "Where something goes, and the handles that move it.",
		names = {
			"alt-arrow-up",
			"alt-arrow-down",
			"alt-arrow-left",
			"alt-arrow-right",
			"alt-arrow-right-bold",
			"arrow-up",
			"arrow-down",
			"arrow-left",
			"arrow-right",
			"arrow-up-right",
			"map-arrow-right",
			"expand-arrows",
			"collapse-arrows",
			"refresh",
			"restart",
			"drag-handle",
			"grip",
			"grip-horizontal",
			"split-columns",
		},
	},
	{
		title = "Actions",
		about = "What a button does.",
		names = {
			"plus",
			"minus",
			"close",
			"close-thin",
			"close-circle",
			"check",
			"more-horizontal",
			"search",
			"magnifer",
			"copy",
			"clipboard",
			"scissors",
			"pen",
			"pen-new-square",
			"trash-bin-minimalistic",
			"download",
			"upload-minimalistic",
			"archive-minimalistic",
			"archive-up-minimalistic",
			"paperclip",
			"pin",
			"tag",
			"flag",
			"star",
			"star-bold",
			"stop",
			"eye",
			"eye-closed",
			"wrap-text",
			"list",
			"tuning",
			"settings",
			"settings-minimalistic",
		},
	},
	{
		title = "Agents",
		about = "A chat, what its agent may do, and what it's doing.",
		names = {
			"bot",
			"chat-add",
			"chat-round-line",
			"side-chat",
			"access-supervised",
			"access-edits",
			"access-full",
			"status-working",
			"status-input",
			"status-approval",
			"status-done",
			"status-failed",
			"status-woke",
			"action-build",
			"action-configure",
			"action-debug",
			"action-lint",
			"action-play",
			"action-test",
			"checklist",
			"magic-stick",
			"lightbulb-minimalistic",
			"fast-tier",
			"fast-tier-bold",
		},
	},
	{
		title = "Code and Git",
		about = "Files, branches and what changes them.",
		names = {
			"git-branch",
			"git-commit",
			"git-merge",
			"pull-request",
			"pull-request-draft",
			"pull-request-closed",
			"worktree",
			"terminal",
			"command",
			"cursor",
			"keyboard",
			"file-code",
			"file-diff",
			"document",
			"document-add",
			"folder",
			"folder-with-files",
			"project-default",
		},
	},
	{
		title = "Notices and state",
		about = "What a line wants you to know.",
		names = {
			"info-circle",
			"info-square",
			"check-circle",
			"danger-triangle",
			"shield-check",
			"lock-keyhole-unlocked",
			"wifi-off",
			"bell",
			"inbox",
			"clock-circle",
			"calendar",
		},
	},
	{
		title = "People, devices and places",
		about = "Who, and on what.",
		names = {
			"user-rounded",
			"users-group-rounded",
			"hand-shake",
			"wallet",
			"laptop",
			"monitor",
			"smartphone",
			"remote-server",
			"cloud",
			"global",
			"plug-circle",
			"widget",
			"microphone",
			"volume-loud",
		},
	},
	{
		title = "Appearance and emoji",
		about = "Themes, pictures and the emoji picker's categories, then Zeron's own mark.",
		names = {
			"sun",
			"moon",
			"palette",
			"palette-search",
			"gallery",
			"emoji-funny-circle",
			"heart-angle",
			"leaf",
			"donut-bitten",
			"football",
			"bus",
			"zeron-logo",
		},
	},
}

-- What no family names: a new glyph shows at once, and asks to be sorted.
local function unsorted(): { string }
	local named: { [string]: boolean } = {}
	for _, family in FAMILIES do
		for _, name in family.names do
			named[name] = true
		end
	end
	local out: { string } = {}
	for name in SVGS do
		if not named[name] then
			table.insert(out, name)
		end
	end
	table.sort(out)
	return out
end

local function total(): number
	local n = 0
	for _ in SVGS do
		n += 1
	end
	return n
end

local query = ui.state("icons_query", "")
local copied = ui.state("icons_copied", "")
local copies = 0

local function matches(name: string): boolean
	local q = string.lower(query:get())
	return q == "" or string.find(name, q, 1, true) ~= nil
end

local function shown(names: { string }): number
	local n = 0
	for _, name in names do
		if matches(name) then
			n += 1
		end
	end
	return n
end

local function copy(name: string)
	ui.clipboard.write(name)
	copied:set(name)
	copies += 1
	local this = copies
	ui.after(1400, function()
		if this == copies then
			copied:set("")
		end
	end)
end

local CELL_W, CELL_H = 124, 72

-- A glyph over its name; pressed, its name is on the clipboard.
local function cell(name: string): Node
	return ui.show(function(): boolean
		return matches(name)
	end, ui.button {
		id = `icon-{name}`,
		label = name,
		tooltip = name,
		direction = "column",
		justify = "between",
		items = "start",
		w = CELL_W,
		h = CELL_H,
		p = "$space.2",
		rounded = "$radius.lg",
		bg = "transparent",
		color = "$text.primary",
		hover = { bg = "$hover" },
		active = { bg = "$pressed" },
		focus = control.ring,
		cursor = "pointer",
		selectable = false,
		on_click = function()
			copy(name)
		end,
		ds.Icon { name = name :: any, size = "xl" },
		ui.div {
			self = "stretch",
			min_w = 0,
			ds.FadeText {
				function(): string
					return if copied:get() == name then "Copied" else name
				end,
				style = "mono_small",
				tone = "tertiary",
			},
		},
	})
end

local function family_section(title: string, about: string, names: { string }): Node
	local cells: { Child } = {}
	for _, name in names do
		table.insert(cells, cell(name))
	end
	return ui.show(function(): boolean
		return shown(names) > 0
	end, ui.column {
		self = "stretch",
		board.Section {
			title = title,
			description = `{about} {#names} {if #names == 1 then "icon" else "icons"}.`,
			specimen.Set { direction = "row", gap = "$zeron.space.hair", table.unpack(cells) },
		},
	})
end

-- The glyphs drawn in code because they move, each the app's own piece.
local sidebar_open = ui.state("icons_sidebar", true)
local panel_open = ui.state("icons_panel", true)
local fold_closed = ui.state("icons_fold", false)
local context_step = ui.state("icons_context", 1)
local upload_done = ui.state("icons_upload", false)
local step_doing = ui.state("icons_step", true)
local voice_levels = ui.state("icons_voice_levels", { 0.2, 0.7, 0.4, 0.9, 0.5, 0.25, 0.8, 0.45, 0.65, 0.3, 0.55, 0.2 })
local voice_phase = ui.state("icons_voice_phase", "listening")
local CONTEXT = { 0.35, 0.8, 0.95 }
local DRAWN_W, DRAWN_H = 164, 92

type Drawn = { id: string, name: string, about: string, press: (() -> ())?, glyph: Node }

-- A drawn glyph over its name and what it is. With `press`, a button that
-- plays it; a loop just runs.
local function drawn(d: Drawn): Node
	local box: { [any]: any } = {
		id = `icon-drawn-{d.id}`,
		direction = "column",
		justify = "between",
		items = "start",
		w = DRAWN_W,
		h = DRAWN_H,
		p = "$space.2",
		rounded = "$radius.lg",
		color = "$text.primary",
		ui.row { h = 24, items = "center", d.glyph },
		ui.column {
			self = "stretch",
			min_w = 0,
			ds.FadeText { d.name, style = "mono_small", tone = "secondary" },
			ds.FadeText { d.about, style = "footnote", tone = "tertiary" },
		},
	}
	if not d.press then
		return ui.div(box)
	end
	box.label = `{d.name}: {d.about}`
	box.bg = "transparent"
	box.hover = { bg = "$hover" }
	box.active = { bg = "$pressed" }
	box.focus = control.ring
	box.cursor = "pointer"
	box.selectable = false
	box.on_click = d.press
	return ui.button(box)
end

local function toggle(state: State<boolean>): () -> ()
	return function()
		state:set(not state:peek())
	end
end

local function drawn_glyphs(): { Child }
	return {
		drawn {
			id = "sidebar",
			name = "ds.SidebarIcon",
			about = "The sidebar's toggle",
			press = toggle(sidebar_open),
			glyph = ds.SidebarIcon { open = sidebar_open, size = icon_sizes.xl, ink = "$text.primary" },
		},
		drawn {
			id = "panel",
			name = "SidebarIcon, right",
			about = "The panel's toggle",
			press = toggle(panel_open),
			glyph = ds.SidebarIcon { open = panel_open, side = "right", size = icon_sizes.xl, ink = "$text.primary" },
		},
		drawn {
			id = "fold",
			name = "git.chevron",
			about = "A fold, turning",
			press = toggle(fold_closed),
			glyph = git.chevron(function(): number
				return if fold_closed:get() then 1 else 0
			end, icon_sizes.xl),
		},
		drawn {
			id = "context",
			name = "context_usage.Ring",
			about = "How full the context is",
			press = function()
				context_step:set(context_step:peek() % #CONTEXT + 1)
			end,
			glyph = context_usage.Ring {
				fraction = function(): number
					return CONTEXT[context_step:get()]
				end,
			},
		},
		drawn {
			id = "upload",
			name = "UploadRing",
			about = "An attachment uploading",
			press = toggle(upload_done),
			glyph = composer_cargo.UploadRing(function(): number
				return if upload_done:get() then 1 else 0.3
			end, "$accent", "$border.strong"),
		},
		drawn {
			id = "step",
			name = "StepRing",
			about = "A plan's step",
			press = toggle(step_doing),
			glyph = ui.show(function(): boolean
				return step_doing:get()
			end, composer_dock.StepRing(icon_sizes.lg, true), composer_dock.StepRing(icon_sizes.lg, false)),
		},
		drawn {
			id = "voice",
			name = "VoiceWave",
			about = "Dictating, then transcribing",
			press = function()
				voice_phase:set(if voice_phase:peek() == "listening" then "finalizing" else "listening")
			end,
			glyph = ui.div { w = 96, h = 16, color = "$text.primary", VoiceWave { levels = voice_levels, phase = voice_phase } },
		},
		drawn {
			id = "working",
			name = "StatusIcon",
			about = "An agent working",
			glyph = ds.StatusIcon { kind = "working", size = icon_sizes.xl },
		},
		drawn {
			id = "connecting",
			name = "StatusIcon",
			about = "Connecting",
			glyph = ds.StatusIcon { kind = "connecting", size = icon_sizes.xl },
		},
		drawn {
			id = "progress",
			name = "ds.ProgressRing",
			about = "Work of unknown size",
			glyph = ds.ProgressRing { size = icon_sizes.xl, label = "Working" },
		},
		drawn {
			id = "agent",
			name = "AgentLoader",
			about = "The agent, not wired yet",
			glyph = AgentLoader { glyph = "agent", size = icon_sizes.xl },
		},
		drawn {
			id = "subagent",
			name = "AgentLoader",
			about = "A subagent, not wired yet",
			glyph = AgentLoader { glyph = "subagent", size = icon_sizes.xl },
		},
	}
end

-- The icon scale (ds/icon_sizes), small to large. `sm`, `md` and `lg` are
-- the glyph beside a control's text at that size.
local SIZES: { icon_sizes.Name } = { "micro", "xxs", "xs", "sm", "md", "lg", "xl", "xxl" }

local function size_role(step: icon_sizes.Name): string
	return if step == "sm" or step == "md" or step == "lg" then `control {step}` else "on its own"
end

local INKS = { "text.primary", "text.secondary", "text.tertiary", "accent", "success", "warning", "danger" }
local FILES = {
	"init.luau",
	"main.rs",
	"index.ts",
	"App.tsx",
	"styles.css",
	"README.md",
	"package.json",
	"Cargo.toml",
	".gitignore",
	"photo.png",
	"unknown",
}
local FOLDERS = { "src", "assets", "tests", "docs", "anything" }

return {
	id = "icons",
	title = "Icons",
	about = "Every glyph, the sizes they're drawn at, their ink and stroke.",
	board = true,
	demo = function(): Node
		local all: { string } = {}
		for name in SVGS do
			table.insert(all, name)
		end
		local families: { Child } = {}
		for _, family in FAMILIES do
			table.insert(families, family_section(family.title, family.about, family.names))
		end
		local rest = unsorted()
		if #rest > 0 then
			table.insert(families, family_section("Not sorted yet", "In ds/icon, in no family of this page.", rest))
		end
		local sizes: { Child } = {}
		for _, step in SIZES do
			table.insert(
				sizes,
				specimen.Spec {
					name = step,
					detail = `{icon_sizes[step]} · {size_role(step)}`,
					w = 96,
					ui.row {
						h = icon_sizes.xxl,
						items = "center",
						color = "$text.primary",
						ds.Icon { name = "settings", size = step },
					},
				}
			)
		end
		local inks: { Child } = {}
		for _, token in INKS do
			table.insert(
				inks,
				specimen.Spec {
					name = token,
					w = 104,
					ds.Icon { name = "bell", size = "xl", color = `${token}` },
				}
			)
		end
		local files: { Child } = {}
		for _, name in FILES do
			table.insert(files, specimen.Spec { name = name, w = 112, FileIcon { name = name, size = icon_sizes.xl } })
		end
		for _, name in FOLDERS do
			table.insert(
				files,
				specimen.Spec { name = `{name}/`, w = 112, FileIcon { name = name, dir = true, size = icon_sizes.xl } }
			)
		end
		local body: { Child } = {
			board.Section {
				title = "Drawn and animated",
				description = "Drawn in code because they move, so they aren't in the set below. Press one that has two states to play it.",
				specimen.Set { direction = "row", gap = "$zeron.space.hair", table.unpack(drawn_glyphs()) },
			},
			board.Section {
				title = "Sizes",
				description = "One scale of eight steps, by name: ds.Icon { size = \"md\" }, the default. sm, md and lg are the glyph beside a control's text at that size.",
				specimen.Set { direction = "row", gap = "$space.4", table.unpack(sizes) },
			},
			board.Section {
				title = "Ink",
				description = "A glyph has no colour of its own: it takes its parent's text colour, or `color`.",
				specimen.Set { direction = "row", gap = "$space.4", table.unpack(inks) },
			},
			board.Section {
				title = "Stroke",
				description = "Drawn at its size, a glyph's stroke scales with it. With glyph_stroke, as in the title bar, it keeps the theme's weight (zeron.glyph.stroke) at any size.",
				specimen.Set {
					direction = "row",
					gap = "$space.7",
					specimen.Spec {
						name = "default",
						detail = "scales with the size",
						ui.row {
							gap = "$space.3",
							items = "center",
							color = "$text.primary",
							ds.Icon { name = "settings", size = "sm" },
							ds.Icon { name = "settings", size = "md" },
							ds.Icon { name = "settings", size = "xxl" },
						},
					},
					specimen.Spec {
						name = "glyph_stroke = true",
						detail = function(): string
							return `{string.format("%.2f", ui.theme.get("zeron.glyph.stroke") :: number)} pt at any size`
						end,
						ui.row {
							gap = "$space.3",
							items = "center",
							color = "$text.primary",
							ds.Icon { name = "settings", size = "sm", glyph_stroke = true },
							ds.Icon { name = "settings", size = "md", glyph_stroke = true },
							ds.Icon { name = "settings", size = "xxl", glyph_stroke = true },
						},
					},
				},
			},
			board.Section {
				title = "Files and folders",
				description = "A set of its own, in its own colours, chosen by the name: its exact name, then its extension, then the plain file or folder. Each is drawn twice, for dark and light.",
				specimen.Set { direction = "row", gap = "$space.5", table.unpack(files) },
			},
			board.Section {
				title = "Every glyph",
				description = "Press one to copy its name, for ds.Icon { name = … }.",
				ds.SearchField {
					value = query,
					placeholder = `Filter {total()} icons`,
					name = "Filter icons",
					results = function(): number
						return shown(all)
					end,
					w = 320,
				},
				ui.show(function(): boolean
					return shown(all) == 0
				end, ds.Text {
					function(): string
						return `No icon has "{query:get()}" in its name.`
					end,
					tone = "tertiary",
				}),
			},
		}
		for _, section in families do
			table.insert(body, section)
		end
		return board.Board {
			id = "icons-board",
			title = "Icons",
			lede = "One line set for the interface, drawn on a 24-unit grid and tinted by the text around it, and a coloured set for files and folders.",
			source = "assets/icons/ui · ds/icon.luau · ds/icon_sizes.luau · ds/icon_svgs.luau · ds/file_icons.luau",
			table.unpack(body),
		}
	end,
}
