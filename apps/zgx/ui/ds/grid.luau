local FadeText = require("@self/fade_text")
local Text = require("@self/text")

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
		w = grid.name,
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
			w = column.w,
			shrink = 0,
			justify = "end",
			hidden = function(): boolean
				local w = width:get()
				return w > 0 and w < column.min
			end,
			Text {
				function(): string
					local list = cells()
					return (list and list[i]) or ""
				end,
				style = "caption",
				tone = "tertiary",
				tabular = true,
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
	end, Text {
		function(): string
			return text() or ""
		end,
		style = "footnote",
		shrink = 0,
		pr = "$space.2",
		color = function(): string
			return if strong and strong() then "$text.primary" else "$text.secondary"
		end,
	})
end

return M
