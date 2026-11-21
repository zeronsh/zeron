local Icon = require("@self/icon")
local icon_button = require("@self/icon_button")
local Tooltip = require("@self/tooltip")
local control = require("@self/control")

-- (`pin`: held in its hover or pressed face, for the styleguide: ds/pin.)
local pin = require("@self/pin")
local recipe = pin.variants {
	base = {
		shrink = 0,
		items = "center",
		justify = "center",
		p = 0,
		rounded = "$zeron.icon_button.radius",
		bg = "#00000000",
		cursor = "pointer",
		hover = { bg = "$hover", color = "$text.primary" },
		active = { bg = "$pressed", color = "$text.primary" },
		disabled = { bg = "#00000000", color = "$text.disabled", cursor = "default" },
	},
	variants = {
		size = {
			sm = { w = "$zeron.icon_button.sm", h = "$zeron.icon_button.sm", text_size = "$font.size.sm" },
			md = { w = "$zeron.icon_button.md", h = "$zeron.icon_button.md", text_size = "$font.size.md" },
			lg = { w = "$zeron.icon_button.lg", h = "$zeron.icon_button.lg", text_size = "$font.size.md" },
		},
		tone = {
			normal = { color = "$text.secondary" },
			quiet = { color = "$text.tertiary" },
		},
		on = { [true] = {}, [false] = {} },
	},
	compound = {
		{
			on = true,
			bg = "$zeron.selected.flat.bg",
			color = "$text.primary",
			hover = { bg = "$zeron.selected.flat.bg" },
			active = { bg = "$zeron.selected.flat.bg" },
		},
	},
	defaults = { size = "md", tone = "normal", on = false },
}

export type Props = Merge<ContainerProps, {
	on: State<boolean>,
	label: Label,
	icon: (Icon.Name | () -> Icon.Name)?,
	text: string?,
	size: icon_button.Size?,
	tone: icon_button.Tone?,
	tooltip: (string | Message | Node | (() -> string) | false)?,
	tooltip_side: icon_button.Side?,
	on_change: ((on: boolean) -> ())?,
	pin: pin.Pin?,
}>

return function(props: Props): Node
	local p = table.clone(props) :: any
	local on = props.on
	local size: icon_button.Size = props.size or "md"
	p.variants = recipe { size = size, tone = props.tone, on = on :: any, pin = props.pin }
	p.on, p.size, p.tone, p.icon, p.text, p.tooltip_side, p.on_change, p.pin = nil, nil, nil, nil, nil, nil, nil, nil
	if props.tooltip == false then
		p.tooltip = nil
	elseif props.tooltip == nil then
		local label: any = props.label
		p.tooltip = if type(label) == "string" then label elseif control.is_message(label) then label:get() else nil
	else
		p.tooltip = Tooltip.of(props.tooltip)
	end
	if p.tooltip then
		p.tooltip_placement = icon_button.placement(props.tooltip_side)
	end
	p.role = "checkbox"
	p.checked = function(): boolean
		return on:get()
	end
	p.on_click = function()
		local v = not on:peek()
		on:set(v)
		if props.on_change then
			props.on_change(v)
		end
	end
	local icon = props.icon
	if icon ~= nil then
		local name: Icon.Name | () -> Icon.Name = icon
		p[1] = Icon { name = name, size = icon_button.glyph_size(size) }
	elseif props.text then
		p[1] = ui.text {
			props.text,
			literal = true,
			font = "$font.mono",
			weight = "$font.weight.medium",
		}
	end
	return ui.button(p)
end
