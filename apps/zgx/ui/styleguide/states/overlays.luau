-- Dialogs' and sheets' states: a dialog at each size, each kind open and
-- busy (a typed word not yet typed: its confirm can't go), then a sheet
-- with a foot, without one, and from the window's foot. Each panel as it
-- stands open, in the page (ds/dialog's DialogPanel and SheetPanel).
local ds = require("@ds")
local dialog = require("@ds/dialog")
local specimen = require("@styleguide/doc/specimen")

-- (The panels read no `open`; the type asks for one.)
local still = ui.state("sg_overlays_still", false)
local name = ui.state("sg_overlays_name", "Design system primitives")
local draft = ui.state("sg_overlays_draft", false)

local function yes(): boolean
	return true
end

type Kind = { label: string, h: number, props: { [any]: any } }

return function(): { Child }
	local KINDS: { Kind } = {
		{
			label = "default",
			h = 200,
			props = {
				title = "Rename the chat",
				confirm = { label = "Rename" },
				ds.TextField { value = name, w_full = true, name = "Name" },
			},
		},
		{
			label = "danger",
			h = 200,
			props = {
				title = "Discard 3 changes?",
				body = "The edits to badge.luau and tokens.luau go for good.",
				tone = "danger",
				confirm = { label = "Discard" },
			},
		},
		{
			label = "with an icon",
			h = 220,
			props = {
				title = "Install the GitHub app?",
				body = "Zeron reads pull requests and checks through it.",
				icon = "git-branch",
				confirm = { label = "Install" },
			},
		},
		{
			label = "a word to type",
			h = 280,
			props = {
				title = "Delete zeron/primitives?",
				body = "The branch goes from this Mac and from origin.",
				tone = "danger",
				confirm_text = "zeron/primitives",
				confirm = { label = "Delete branch" },
			},
		},
		{
			label = "a way aside",
			h = 200,
			props = {
				title = "Update 3 agents?",
				body = "Claude, Codex and OpenCode have new versions.",
				confirm = { label = "Update" },
				aside = { label = "Skip these" },
			},
		},
	}
	local kinds: { any } = {}
	for _, kind in KINDS do
		local open = table.clone(kind.props)
		open.open = still
		local busy = table.clone(kind.props)
		busy.open = still
		busy.confirm = { label = kind.props.confirm.label, busy = yes }
		table.insert(kinds, {
			label = kind.label,
			h = kind.h,
			cells = { dialog.DialogPanel(open :: any), dialog.DialogPanel(busy :: any) },
		})
	end

	local sizes: { any } = {}
	for _, size in { "sm", "md", "lg" } do
		table.insert(sizes, {
			label = size,
			h = 200,
			cells = {
				dialog.DialogPanel {
					open = still,
					size = size :: any,
					title = "Discard 3 changes?",
					body = "The edits to badge.luau, tokens.luau and zeron-dark.json go for good.",
					tone = "danger",
					confirm = { label = "Discard" },
				},
			},
		})
	end

	local function form(): { Child }
		return {
			ds.TextField { value = name, label = "Title", w_full = true },
			ds.Checkbox { value = draft, label = "Open as a draft" },
		}
	end
	local footed = form() :: { [any]: any }
	footed.open = still
	footed.title = "New pull request"
	footed.description = "From zeron/primitives into main."
	footed.h = 360
	footed.foot = ui.row {
		gap = "$space.2",
		ds.Button { "Cancel", tone = "secondary" },
		ds.Button { "Create pull request" },
	}
	local bare = form() :: { [any]: any }
	bare.open = still
	bare.title = "New pull request"
	bare.description = "From zeron/primitives into main."
	bare.h = 360
	local output = ui.text {
		"pre-commit: luau-lsp … ok\npre-commit: zgx lint … ok",
		font = "$font.mono",
		text_size = "$font.size.sm",
		color = "$text.secondary",
		wrap = true,
	}

	return {
		specimen.Set {
			specimen.Matrix { columns = { "sm, md, lg" }, rows = sizes, cell_w = 580 },
		},
		specimen.Set {
			specimen.Matrix { columns = { "open", "busy" }, rows = kinds, cell_w = 400 },
		},
		specimen.Set {
			specimen.Matrix {
				columns = { "a foot", "no foot: its ×" },
				rows = {
					{
						label = "end",
						h = 380,
						cells = { dialog.SheetPanel(footed :: any), dialog.SheetPanel(bare :: any) },
					},
				},
				cell_w = 420,
			},
			specimen.Matrix {
				columns = { "no foot: its ×" },
				rows = {
					{
						label = "from the foot",
						h = 220,
						cells = {
							dialog.SheetPanel { open = still, title = "Run output", side = "bottom", size = 200, output },
						},
					},
				},
				cell_w = 580,
			},
		},
	}
end
