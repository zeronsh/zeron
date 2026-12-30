local FORMULA = { w = 74, ascent = 16, descent = 6 }

local function formula(): Node
	return ui.canvas {
		w = FORMULA.w,
		h = FORMULA.ascent + FORMULA.descent,
		draw = function(c: any)
			c:rect(0, 0, FORMULA.w, FORMULA.ascent + FORMULA.descent, "#888888")
		end,
	}
end

local ok, why = pcall(function()
	return ui.rich { "where ", formula(), " holds, and the words wrap around it as a word would." }
end)
ui.state("node_in_rich", if ok then "accepted" else tostring(why))

return ui.column {
	w = 320,
	gap = 16,
	p = 16,
	ui.row {
		id = "row",
		items = "end",
		ui.text { "where " },
		formula(),
		ui.text { " holds, and the words wrap around it as a word would." },
	},
}
