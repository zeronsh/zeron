local control = require("@self/control")
local Text = require("@self/text")

local M = {}

M.HEIGHT = 20

export type Props = {
	label: () -> string,
	open: () -> boolean,
	on_click: () -> (),
	class: string?,
	place: { [string]: any }?,
}

function M.FoldButton(props: Props): Node
	local node: { [any]: any } = {
		label = props.label,
		expanded = props.open,
		class = props.class,
		h = M.HEIGHT,
		px = "$zeron.space.tight",
		items = "center",
		rounded = "$radius.sm",
		bg = "$zeron.secondary.bg",
		color = "$text.secondary",
		hover = control.WASH_FIRM,
		active = { bg = "$zeron.secondary.active", color = "$text.primary" },
		focus = control.ring,
		cursor = "pointer",
		selectable = false,
		on_click = props.on_click,
		Text {
			props.label,
			style = "label",
			tone = "inherit",
		},
	}
	for k, v in props.place or {} do
		node[k] = v
	end
	return ui.button(node)
end

return M
