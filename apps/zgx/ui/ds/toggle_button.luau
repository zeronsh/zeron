local Icon = require("@self/icon")
local icon_button = require("@self/icon_button")
local Tooltip = require("@self/tooltip")
local control = require("@self/control")

local control = require("@self/control")

-- (`pin`: held in its hover or pressed face, for the styleguide: ds/pin.)
local pin = require("@self/pin")

-- Out of reach: the one dim, each tone's own ink kept (on keeps its wash,
-- so on and off still differ).
local function off(ink: string): { [string]: any }
	local styles = table.clone(control.DISABLED) :: { [string]: any }
	styles.color = ink
	return styles
end

local recipe = pin.variants {
	base = {
		shrink = 0,
		items = "center",
		justify = "center",
		p = 0,
		rounded = "$zeron.icon_button.radius",
		bg = "transparent",
		cursor = "pointer",
		hover = control.wash("$text.primary"),
		active = { bg = "$pressed", color = "$text.primary" },
		focus = control.ring,
	},
	variants = {
		size = {
			sm = { w = "$zeron.icon_button.sm", h = "$zeron.icon_button.sm", text_size = "$font.size.sm" },
			md = { w = "$zeron.icon_button.md", h = "$zeron.icon_button.md", text_size = "$font.size.md" },
			lg = { w = "$zeron.icon_button.lg", h = "$zeron.icon_button.lg", text_size = "$font.size.md" },
		},
		-- IconButton's four tones, as its type says.
		tone = {
			normal = { color = "$text.secondary", disabled = off("$text.secondary") },
			quiet = { color = "$text.tertiary", disabled = off("$text.tertiary") },
			danger = {
				color = "$text.tertiary",
				hover = control.WASH_DANGER,
				active = { bg = "$zeron.menu.danger", color = "$danger" },
				disabled = off("$text.tertiary"),
			},
			bar = {
				color = "$zeron.bar.ink",
				hover = control.WASH_BAR,
				active = { bg = "$zeron.bar.pressed", color = "$zeron.bar.ink" },
				disabled = off("$zeron.bar.ink"),
			},
		},
		on = { [true] = {}, [false] = {} },
	},
	compound = {
		{
			on = true,
			bg = "$zeron.selected.flat.bg",
			color = "$text.primary",
			hover = control.WASH_SELECTED,
			active = control.WASH_SELECTED,
			disabled = off("$text.primary"),
		},
	},
	defaults = { size = "md", tone = "normal", on = false },
}

export type Props = Merge<ContainerProps, {
	-- On or off: a state it flips, or a value or a function it shows (the
	-- caller's `on_change` then turns it).
	on: State<boolean> | boolean | () -> boolean,
	-- (Its tooltip a plain name's or a message's only.)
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
	local given: any = props.on
	-- (A state it flips; a value or a function it reads.)
	local state: State<boolean>? = if type(given) == "table" or type(given) == "userdata" then given else nil
	local function on(): boolean
		return control.value(given) == true
	end
	local size: icon_button.Size = props.size or "md"
	p.variants = recipe { size = size, tone = props.tone, on = (if state then state else on) :: any, pin = props.pin }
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
	p.checked = on
	p.on_click = function()
		local v = not (if state then state:peek() else on())
		if state then
			state:set(v)
		end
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
