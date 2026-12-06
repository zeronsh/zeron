local ds = require("@ds")

local M = {}

function M.row(...: Child): Node
	return ui.row { gap = "$space.3", items = "center", flex_wrap = true, ... }
end

-- A titled run of examples on a page: its name, small, over a card that
-- holds them (the styleguide's specimen card, styleguide/doc/specimen
-- `Set`), so every page lays its examples out alike, with room round them.
function M.block(title: string, ...: Child): Node
	return ui.column {
		self = "stretch",
		gap = "$space.3",
		ds.Text {
			title,
			style = "caption_strong",
			tone = "tertiary",
		},
		ui.column {
			self = "stretch",
			min_w = 0,
			gap = "$space.4",
			p = "$space.6",
			bg = "$surface.raised",
			rounded = "$radius.xl",
			border = 1,
			border_color = "$border.subtle",
			...,
		},
	}
end

function M.page(...: Child): Node
	return ui.column { self = "stretch", gap = "$space.7", ... }
end

function M.form(...: Child): Node
	return ui.column { gap = "$space.4", w = 320, ... }
end

return M
