-- Tabs' states: each look and size as a run of three, the chosen tab, one
-- at rest and one disabled, with labels alone and with a glyph and a count.
local Tabs = require("@ds/tabs")
local specimen = require("@styleguide/doc/specimen")

local KINDS = {
	{ look = "underline", size = "md" },
	{ look = "underline", size = "sm" },
	{ look = "pill", size = "md" },
	{ look = "pill", size = "sm" },
}

local PLAIN = {
	{ value = "chats", label = "Chats" },
	{ value = "branches", label = "Branches" },
	{ value = "agents", label = "Agents", disabled = true },
}
local RICH = {
	{ value = "chats", label = "Chats", icon = "chat-round-line", count = 8 },
	{ value = "branches", label = "Branches", icon = "git-branch", count = 3 },
	{ value = "agents", label = "Agents", icon = "checklist", disabled = true },
}

-- A tab run's own choice, so each cell keeps the first chosen.
local values: { State<string> } = {}
for i = 1, #KINDS * 2 do
	table.insert(values, ui.state(`sg_tabs_value_{i}`, "chats"))
end

return function(): { Child }
	local rows: { any } = {}
	for i, kind in KINDS do
		local function run(options: { any }, n: number): Node
			return ui.column {
				w_full = true,
				Tabs {
					value = values[(i - 1) * 2 + n],
					options = options,
					look = kind.look :: any,
					size = kind.size :: any,
					label = "Project",
				},
			}
		end
		table.insert(rows, {
			label = `{kind.look} {kind.size}`,
			cells = { run(PLAIN, 1), run(RICH, 2) },
		})
	end
	return {
		specimen.Set {
			id = "states-tabs-1",
			specimen.Matrix {
				columns = { "chosen · rest · disabled", "with a glyph and a count" },
				rows = rows,
				cell_w = 340,
			},
		},
	}
end
