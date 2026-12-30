local FadeText = require("@self/fade_text")

local M = {}

export type Column = { w: number, min: number }
export type Grid = { name: number, columns: { Column } }

function M.measure(width: State<number>): (size: { w: number, h: number }) -> ()
	return function(size: { w: number, h: number })
		if math.abs(width:peek() - size.w) >= 1 then
			width:set(size.w)
		end
	end
end

function M.name(grid: Grid, text: () -> string, props: { [string]: any }?): Node
	local node: { [any]: any } = {
		text,
		literal = true,
		w = ui.raw(grid.name, "the grid's name column"),
		shrink = 0,
		text_size = "$font.size.md",
		color = "$text.primary",
	}
	for k, v in props or {} do
		node[k] = v
	end
	return FadeText(node)
end

function M.cells(grid: Grid, width: State<number>, cells: () -> { string }?): { Node }
	local out: { Node } = {}
	for i, column in grid.columns do
		table.insert(out, ui.row {
			w = ui.raw(column.w, "the grid's column"),
			shrink = 0,
			justify = "end",
			hidden = function(): boolean
				local w = width:get()
				return w > 0 and w < column.min
			end,
			ui.text {
				function(): string
					local list = cells()
					return (list and list[i]) or ""
				end,
				tabular = true,
				text_size = "$font.size.sm",
				color = "$text.tertiary",
			},
		})
	end
	return out
end

function M.gap(): Node
	return ui.div { grow = 1, min_w = 0 }
end

function M.trail(text: () -> string?, strong: (() -> boolean)?): Node
	return ui.show(function(): boolean
		return text() ~= nil
	end, ui.text {
		function(): string
			return text() or ""
		end,
		shrink = 0,
		pr = "$space.2",
		text_size = "$font.size.xs",
		color = function(): string
			return if strong and strong() then "$text.primary" else "$text.secondary"
		end,
	})
end

return M
