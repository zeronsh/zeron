local ds = require("@ds")

local M = {}

function M.row(...: Child): Node
	return ui.row { gap = "$space.3", items = "center", flex_wrap = true, ... }
end

function M.block(title: string, ...: Child): Node
	return ui.column {
		gap = "$space.3",
		ds.Text { title, style = "label", tone = "tertiary" },
		...,
	}
end

function M.page(...: Child): Node
	return ui.column { gap = "$space.6", ... }
end

function M.form(...: Child): Node
	return ui.column { gap = "$space.4", w = 320, ... }
end

return M
