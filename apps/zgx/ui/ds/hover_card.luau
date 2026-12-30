local glass = require("@self/glass")

local M = {}

export type Kind = "card" | "tip"

function M.frame(props: { [any]: any }, _kind: Kind?): { [any]: any }
	props.class = if props.class then `{props.class} hover-card-frame` else "hover-card-frame"
	return glass.style(props, "menu")
end

export type Props = Merge<ContainerProps, { [number]: Child }>

function M.Card(props: Props): Node
	return ui.column(M.frame(table.clone(props), "card"))
end

function M.Tip(props: Props): Node
	return ui.column(M.frame(table.clone(props), "tip"))
end

return M
