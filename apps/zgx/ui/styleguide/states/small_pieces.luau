-- Small pieces' states: a section title alone and with a trail at its end,
-- then a hint in each tone, on one line and wrapping.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

return function(): { Child }
	local titles: { any } = {
		{
			label = "section title",
			h = 40,
			cells = {
				ds.SectionTitle { "Projects" },
				ds.SectionTitle { "Projects", trail = ds.Count { n = 12 } },
				ds.SectionTitle {
					"Projects",
					trail = ds.IconButton { icon = "plus", label = "Add a project", size = "sm", tone = "quiet" },
				},
			},
		},
	}
	local hints: { any } = {}
	for _, tone in { "tertiary", "secondary", "danger" } do
		local t = tone :: any
		local short = if tone == "danger"
			then "That branch already exists."
			else "Enter sends, ⇧Enter breaks the line."
		local long = if tone == "danger"
			then "That branch already exists on origin: pick another name or check it out."
			else "Agents run in a worktree of their own; your checkout stays as you left it."
		table.insert(hints, {
			label = tone,
			h = 64,
			cells = { ds.Hint { short, tone = t }, ds.Hint { long, tone = t } },
		})
	end
	return {
		specimen.Set {
			specimen.Matrix {
				columns = { "alone", "a count at its end", "an action at its end" },
				rows = titles,
				cell_w = 240,
			},
		},
		specimen.Set {
			specimen.Matrix { columns = { "one line", "wrapping" }, rows = hints, cell_w = 280 },
		},
	}
end
