local Tooltip = require("@self/tooltip")

local recipe = ui.variants {
	base = {
		rounded = "$radius.lg",
		border = 1,
		border_color = "#00000000",
	},
	variants = {
		kind = {
			plain = {},
			raised = {
				bg = "$surface.raised",
				border_color = "$zeron.edge",
				inset_shadow = "$zeron.highlight",
				shadow = "$zeron.lift",
			},
			sunken = {
				bg = "$surface.sunken",
				border_color = "$zeron.well.edge",
				inset_shadow = "$zeron.well.inset",
			},
			overlay = {
				bg = "$surface.overlay",
				border_color = "$border",
				inset_shadow = "$zeron.highlight",
				shadow = "$shadow.lg",
				backdrop_blur = 30,
			},
		},
		interactive = {
			[true] = { cursor = "pointer", hover = { bg = "$hover" }, active = { bg = "$pressed" } },
			[false] = {},
		},
		selected = { [true] = {}, [false] = {} },
		current = { [true] = {}, [false] = {} },
		depth = { raised = {}, flat = {} },
	},
	compound = {
		{
			selected = true,
			depth = "raised",
			bg = "$zeron.selected.bg",
			border_color = "$zeron.selected.ring",
			inset_shadow = "$zeron.selected.highlight",
			shadow = "$zeron.selected.lift",
			hover = { bg = "$zeron.selected.bg" },
			active = { bg = "$zeron.selected.bg" },
		},
		{
			selected = true,
			depth = "flat",
			bg = "$zeron.selected.flat.bg",
			hover = { bg = "$zeron.selected.flat.bg" },
			active = { bg = "$zeron.selected.flat.bg" },
		},
		{ current = true, selected = false, depth = "flat", bg = "$hover" },
	},
	defaults = { kind = "plain", interactive = false, selected = false, current = false, depth = "raised" },
}

export type Kind = "plain" | "raised" | "sunken" | "overlay"
export type Depth = "raised" | "flat"
export type Props = Merge<ContainerProps, {
	kind: Kind?,
	depth: Depth?,
	interactive: boolean?,
	selected: (boolean | State<boolean> | () -> boolean)?,
	current: (boolean | State<boolean> | () -> boolean)?,
	[number]: Child,
}>

return function(props: Props): Node
	local p = table.clone(props) :: any
	p.variants = recipe {
		kind = props.kind,
		depth = props.depth,
		interactive = props.interactive or props.on_click ~= nil,
		selected = props.selected :: any,
		current = props.current :: any,
	}
	p.kind, p.depth, p.interactive, p.selected, p.current = nil, nil, nil, nil, nil
	if props.tooltip ~= nil then
		p.tooltip = Tooltip.of(props.tooltip)
	end
	return ui.column(p)
end
