-- Text fields' states: each size empty, filled, wrong and disabled; then its
-- pieces empty and filled; then its count under, past and over its limits.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

-- Each cell its own text, so typing in one leaves the others.
local function text(key: string, v: string): State<string>
	return ui.state(`sg_text_field_{key}`, v)
end

local SIZES = { "sm", "md", "lg" }

local function wrong(): string
	return "That isn't a branch name."
end

return function(): { Child }
	local sizes: { any } = {}
	for _, size in SIZES do
		local s = size :: any
		table.insert(sizes, {
			label = size,
			h = 76,
			cells = {
				ds.TextField { value = text(`{size}_empty`, ""), size = s, placeholder = "Branch name", w_full = true },
				ds.TextField {
					value = text(`{size}_filled`, "zeron/primitives"),
					size = s,
					name = "Branch",
					w_full = true,
				},
				ds.TextField {
					value = text(`{size}_invalid`, "zeron primitives"),
					size = s,
					name = "Branch",
					error = wrong,
					w_full = true,
				},
				ds.TextField {
					value = text(`{size}_disabled`, "main"),
					size = s,
					name = "Branch",
					disabled = true,
					w_full = true,
				},
			},
		})
	end

	-- Empty and filled, each built afresh (a node shows in one place).
	local function pair(key: string, filled: string, props: () -> { [string]: any }): { Node }
		local out: { Node } = {}
		for i, v in { "", filled } do
			local p = props()
			p.value = text(`{key}_{i}`, v)
			p.w_full = true
			table.insert(out, ds.TextField(p :: any))
		end
		return out
	end
	local pieces: { any } = {
		{
			label = "label and hint",
			h = 96,
			cells = pair("label", "Ada Lovelace", function()
				return { label = "Name", placeholder = "Ada Lovelace", hint = "As your team sees it." }
			end),
		},
		{
			label = "icon",
			cells = pair("icon", "zeron/primitives", function()
				return { icon = "git-branch", placeholder = "Branch name" }
			end),
		},
		{
			label = "clear",
			cells = pair("clear", "zeron/primitives", function()
				return { icon = "git-branch", clearable = true, placeholder = "Branch name" }
			end),
		},
		{
			label = "password",
			cells = pair("password", "correct horse", function()
				return { password = true, placeholder = "sk-ant-…", name = "API key" }
			end),
		},
		{
			label = "trailing",
			cells = pair("trailing", "agents", function()
				return { icon = "map-arrow-right", placeholder = "Jump to…", trailing = ds.Kbd { keys = "cmd+k" } }
			end),
		},
		{
			label = "quiet",
			cells = pair("quiet", "comet", function()
				return { icon = "search", quiet = true, placeholder = "Filter projects" }
			end),
		},
	}

	local function counted(key: string, v: string): Node
		local value = text(`count_{key}`, v)
		return ds.TextField {
			value = value,
			name = "Branch",
			w_full = true,
			count = {
				of = function()
					return #value:get()
				end,
				soft = 16,
				max = 24,
			},
		}
	end

	return {
		specimen.Set {
			specimen.Matrix { columns = { "empty", "filled", "invalid", "disabled" }, rows = sizes, cell_w = 200 },
		},
		specimen.Set {
			specimen.Matrix { columns = { "empty", "filled" }, rows = pieces, cell_w = 240 },
		},
		specimen.Set {
			specimen.Matrix {
				columns = { "under", "past soft", "past max" },
				rows = {
					{
						label = "count, 16 and 24",
						h = 76,
						cells = {
							counted("under", "zeron/primitives"),
							counted("soft", "zeron/primitives-states"),
							counted("max", "zeron/primitives-state-grids"),
						},
					},
				},
				cell_w = 240,
			},
		},
	}
end
