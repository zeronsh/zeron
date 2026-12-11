--!strict

local Surface = require("@self/surface")

export type Props = {
	selected: (() -> boolean)?,
	on_click: (() -> ())?,
	on_hover: ((inside: boolean) -> ())?,
	label: any?,
	class: string?,
	id: string?,
	provide: { [string]: any }?,
	role: string?,
	h: any?,
	[number]: Node,
}

local M = {}
M.HOVER, M.PRESSED, M.SELECTED = "$hover", "$pressed", "$zeron.selected.flat.bg"

function M.ListRow(props: Props): Node
	local on_click = props.on_click
	local box: { [any]: any } = {
		id = props.id,
		class = props.class,
		provide = props.provide,
		depth = "flat",
		selected = props.selected or false,
		on_click = on_click,
		on_hover = props.on_hover,
		role = props.role or "button",
		label = props.label,
		focusable = on_click ~= nil,
		rounded = 0,
		border = 0,
		w_full = true,
		h = props.h,
		shrink = 0,
		on_key = if on_click
			then function(e: any): boolean?
				if (e.key == "Enter" or e.key == " " or e.key == "Space") and not (e.cmd or e.ctrl or e.alt) then
					on_click()
					return true
				end
				return nil
			end
			else nil,
	}
	for i, child in props :: any do
		if type(i) == "number" then
			box[i] = child
		end
	end
	return Surface(box :: any)
end

return M
