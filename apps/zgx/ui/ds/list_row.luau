--!strict

local Surface = require("@self/surface")
local control = require("@self/control")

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
	-- Its own corner, on glass or inset in a card (nested in the card's); by
	-- default none, the card's corner clipping it.
	rounded: any?,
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
		-- A list's line, the menus' (ds/control); the ring over its edge
		-- (its card clips it).
		min_h = control.ROW,
		ring = on_click ~= nil,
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
	if props.rounded then
		box.rounded = props.rounded
	end
	for i, child in props :: any do
		if type(i) == "number" then
			box[i] = child
		end
	end
	return Surface(box :: any)
end

return M
