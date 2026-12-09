ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
require("@app/screens/language")

local RollText = require("@ds/roll_text")
local FadeText = require("@ds/fade_text")
local Text = require("@ds/text")
local Tooltip = require("@ds/tooltip")
local Badge = require("@ds/badge")
local Banner = require("@ds/banner")
local Button = require("@ds/button")
local IconButton = require("@ds/icon_button").IconButton
local ToggleButton = require("@ds/toggle_button")
local Surface = require("@ds/surface")
local Field = require("@ds/field")
local Settings = require("@ds/settings")
local Dropdown = require("@ds/dropdown")
local FileTree = require("@ds/file_tree")
local Composer = require("@ds/composer")
local Transcript = require("@ds/transcript")
local Markdown = require("@ds/markdown")
local CommandPalette = require("@ds/command_palette")

-- 1. RollText / literal brace text states
local roll_text = ui.state("v0327_roll_text", "Working 1s: starting")
local brace_text = ui.state("v0327_brace_text", "Initial {k} and ${HOME}")

-- 2. Userdata-in-state / MessageUd states
local nav_value = ui.state("v0327_nav_value", "lang")
local dropdown_value = ui.state("v0327_dropdown_value", "en" :: string?)
local dropdown_open = ui.state("v0327_dropdown_open", 0)
local palette_open = ui.state("v0327_palette_open", false)

-- 3. FileTree detached / deleted node states
local tree_model = FileTree.lines(
	"repo",
	table.concat({
		"src/nested/deep/alpha.luau\t120\tmodified",
		"src/nested/deep/beta.luau\t84\tadded",
		"src/nested/gamma.luau\t42\tuntracked",
		"src/other.luau\t18\t",
	}, "\n")
)
local tree_folds = ui.state("v0327_tree_folds", { "src", "src/nested", "src/nested/deep" })
local tree_action = ui.state("v0327_tree_action", "")
local tree_tick = ui.state("v0327_tree_tick", 0)

ui.effect(function()
	local act = tree_action:get()
	if act == "delete_alpha" then
		FileTree.sync(tree_model, "src/nested/deep", {
			{ name = "beta.luau", dir = false },
		})
		tree_tick:set(tree_tick:peek() + 1)
	elseif act == "delete_nested" then
		FileTree.sync(tree_model, "src", {
			{ name = "other.luau", dir = false },
		})
		tree_tick:set(tree_tick:peek() + 1)
	elseif act == "detach_parent_mid_render" then
		local id = tree_model.by_path["src/nested"]
		if id and tree_model.nodes[id] then
			tree_model.nodes[id].parent = -1
		end
		tree_tick:set(tree_tick:peek() + 1)
	end
end)

-- 4. Layout oscillation states: Composer + Transcript + Markdown
local composer_w = ui.state("v0327_composer_w", 640)
local content_w = ui.state("v0327_content_w", 480)
local transcript_offset = ui.state("v0327_transcript_offset", 0)
local markdown_offset = ui.state("v0327_markdown_offset", 0)

local HARNESSES: { ds.Harness } = { { id = "claude", label = "Claude", mark = "claude" } }
local MODELS: { ds.Model } = {
	{ value = "opus", label = "Opus 5.5", harness = "claude", efforts = { "low", "medium", "high" } },
}
local PROJECTS: { Composer.Project } = {
	{ value = "zeron", label = "zeron-desktop-monorepo", hue = "violet" },
}
local BRANCHES = {
	{ value = "main", label = "main" },
	{ value = "fix/v0327-luau-stability-regression", label = "fix/v0327-luau-stability-regression" },
}
local DEVICES: { Composer.Device } = {
	{ id = "dev-1", label = "macbook-pro-16-m4-max", online = true },
}

local long_blocks: { Transcript.Block } = {}
for j = 1, 60 do
	table.insert(long_blocks, {
		id = `run-blk-{j}`,
		kind = "text",
		text = `RunBlock {j}: virtualized run paragraph with literal braces \{k} and $\{var} spanning multiple wrapped lines so Transcript blocks_of mounts and unmounts runs across overscan.`,
	})
end
local long_msgs: { Transcript.Message } = {
	{
		id = "m-user-1",
		role = "user",
		text = "Start virtualized run test {k}",
	},
	{
		id = "m-runs-1",
		role = "assistant",
		text = "",
		blocks = long_blocks,
	},
}
local transcript_messages = ui.state("v0327_transcript_messages", long_msgs)

local md_parts: { string } = {}
for i = 1, 30 do
	table.insert(
		md_parts,
		`## Section {i}\n\nParagraph {i} with literal braces \`\{k\} = \{art[k]\}\` and enough prose to cross chunk visibility thresholds without oscillating layout passes.\n`
	)
end
local long_markdown = table.concat(md_parts, "\n")

local composer_draft = ui.state("v0327_composer_draft", "")
local composer_access = ui.state("v0327_composer_access", "full" :: string?)
local composer_plan = ui.state("v0327_composer_plan", false)
local composer_model = ui.state("v0327_composer_model", "opus" :: string?)
local composer_effort = ui.state("v0327_composer_effort", "high" :: string?)
local composer_project = ui.state("v0327_composer_project", "zeron" :: string?)
local composer_device = ui.state("v0327_composer_device", "dev-1" :: string?)
local composer_devices = ui.state("v0327_composer_devices", DEVICES)
local composer_checkout = ui.state("v0327_composer_checkout", "worktree" :: string?)
local composer_branch = ui.state("v0327_composer_branch", "fix/v0327-luau-stability-regression" :: string?)
local md_view = ui.ref()
local toggle_on = ui.state("v0327_toggle_on", false)

local Root = ui.component(function(): Node
	return ui.column {
	w_full = true,
	h_full = true,
	p = "$space.4",
	gap = "$space.3",
	overflow = "scroll",

	-- Section 1: Literal text interpolation & RollText
	ui.column {
		id = "sec-literal",
		gap = "$space.1",
		RollText {
			function(): string
				return roll_text:get()
			end,
			id = "roll-dynamic",
		},
		RollText {
			function(): any
				return ui.t("language.en")
			end,
			id = "roll-message",
		},
		FadeText {
			function(): string
				return brace_text:get()
			end,
			id = "fade-dynamic",
		},
		Text {
			function(): string
				return brace_text:get()
			end,
			id = "text-dynamic",
		},
		Badge.Badge {
			function(): string
				return brace_text:get()
			end,
			tooltip = function(): string
				return `Badge tip: {brace_text:get()}`
			end,
		},
		Banner.Callout {
			tone = "info",
			title = function(): string
				return brace_text:get()
			end,
			body = function(): string
				return "Body with {unknown_var} and {:?}"
			end,
		},
		Banner.Banner {
			tone = "warning",
			title = function(): string
				return brace_text:get()
			end,
			body = function(): string
				return "Inline banner with {k} and ${HOME}"
			end,
		},
	},

	-- Section 2: Userdata-in-state & MessageUd unwrapping
	ui.column {
		id = "sec-userdata",
		gap = "$space.2",
		Field.wrap {
			label = ui.t("language.en"),
			error = function(): any
				return ui.t("language.system")
			end,
			box = ui.div { h = 24 },
		},
		Settings.Row {
			label = ui.t("language.en"),
			detail = function(): any
				return ui.t("language.system")
			end,
			ui.div { w = 16, h = 16 },
		},
		Settings.Nav {
			value = nav_value,
			items = function(): { Settings.NavItem }
				return {
					{ heading = ui.t("language.system") },
					{ value = "lang", label = ui.t("language.en") },
					{ value = "other", label = "Other {k}" },
				}
			end,
		},
		Dropdown {
			label = "Msg Dropdown",
			value = dropdown_value,
			open_with = dropdown_open,
			search = "Filter messages…",
			items = function(): { Dropdown.Item }
				return {
					{
						value = "en",
						label = ui.t("language.en"),
						description = ui.t("language.system"),
						hint = ui.t("language.en"),
						tag = ui.t("language.system"),
					},
					{
						value = "braces",
						label = "Choice {k}",
						description = "Desc ${var}",
					},
				}
			end,
		},
		CommandPalette {
			open = palette_open,
			root = {
				id = "root",
				title = ui.t("language.en") :: any,
				items = {
					{ id = "one", label = "Command {k}", section = "Section {s}" },
				},
			},
		},
	},

	-- Section 3: Tooltip function & MessageUd support across primitives
	ui.row {
		id = "sec-tooltips",
		gap = "$space.2",
		IconButton {
			icon = "plus",
			label = "Icon fn tip",
			tooltip = function(): string
				return `Dynamic icon tip: {brace_text:get()}`
			end,
		},
		IconButton {
			icon = "check",
			label = "Icon msg tip",
			tooltip = ui.t("language.en"),
		},
		ToggleButton {
			icon = "search",
			label = "Toggle fn tip",
			on = toggle_on,
			tooltip = function(): string
				return "Dynamic toggle tip {k}"
			end,
		},
		Button {
			"Button fn tip",
			tooltip = function(): string
				return "Dynamic button tip {k}"
			end,
			tooltip_side = "bottom",
		},
		Button {
			"Button msg tip",
			tooltip = ui.t("language.system"),
		},
		Surface {
			p = "$space.2",
			tooltip = function(): string
				return "Dynamic surface tip {k}"
			end,
			ui.text { "Surface target", literal = true },
		},
		Tooltip {
			function(): any
				return ui.t("language.en")
			end,
		},
		Tooltip { "Static tip with {k} and {art[k]}" },
	},

	-- Section 4: FileTree detached/deleted node guides safety
	ui.div {
		id = "sec-file-tree",
		w = 320,
		h = 180,
		ui.presence(function(): number
			return tree_tick:get()
		end, function(): Node
			return FileTree {
				model = tree_model,
				folds = tree_folds,
				w_full = true,
				h_full = true,
			}
		end, { w_full = true, h_full = true }),
	},

	-- Section 5: Layout oscillation resistance (Composer + Transcript + Markdown)
	ui.div {
		id = "sec-composer",
		w = function(): number
			return composer_w:get()
		end :: any,
		Composer {
			value = composer_draft,
			expanded = true,
			access = composer_access,
			plan = composer_plan,
			model = composer_model,
			effort = composer_effort,
			harnesses = HARNESSES,
			models = MODELS,
			project = composer_project,
			projects = PROJECTS,
			device = composer_device,
			devices = composer_devices,
			checkout = composer_checkout,
			branch = composer_branch,
			branches = BRANCHES,
			context = function(): number
				return 0.42
			end,
		},
	},

	ui.div {
		id = "sec-transcript",
		w = function(): number
			return content_w:get()
		end :: any,
		h = 220,
		Transcript.Transcript {
			messages = transcript_messages,
			offset = transcript_offset,
		},
	},

	ui.scroll {
		id = "sec-markdown",
		ref = md_view,
		w = function(): number
			return content_w:get()
		end :: any,
		h = 220,
		offset = markdown_offset,
		Markdown {
			text = function(): string
				return long_markdown
			end,
			window = {
				key = "v0327-md",
				view = md_view,
				offset = markdown_offset,
			},
		},
	},
}
end)

return Root {}
