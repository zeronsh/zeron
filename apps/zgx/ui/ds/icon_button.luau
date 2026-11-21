local Icon = require("@self/icon")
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
			sm = { w = "$zeron.icon_button.sm", h = "$zeron.icon_button.sm" },
			md = { w = "$zeron.icon_button.md", h = "$zeron.icon_button.md" },
			lg = { w = "$zeron.icon_button.lg", h = "$zeron.icon_button.lg" },
		},
		tone = {
			normal = { color = "$text.secondary" },
			quiet = { color = "$text.tertiary" },
			danger = {
				color = "$text.tertiary",
				hover = { bg = "$zeron.menu.danger", color = "$danger" },
				active = { bg = "$zeron.menu.danger", color = "$danger" },
			},
			bar = {
				color = "$zeron.bar.ink",
				hover = { bg = "$zeron.bar.hover", color = "$zeron.bar.ink" },
				active = { bg = "$zeron.bar.pressed", color = "$zeron.bar.ink" },
			},
		},
		lit = { [true] = {}, [false] = {} },
	},
	compound = {
		{ lit = true, bg = "$hover", color = "$text.primary" },
		{ lit = true, tone = "bar", bg = "$zeron.bar.hover", color = "$zeron.bar.ink" },
	},
	defaults = { size = "md", tone = "normal", lit = false },
}

local GLYPH = { sm = "$zeron.icon_button.glyph.sm", md = "$zeron.icon_button.glyph.md", lg = "$zeron.icon_button.glyph.lg" }

export type Size = "sm" | "md" | "lg"
export type Tone = "normal" | "quiet" | "danger" | "bar"
export type Side = "top" | "bottom" | "left" | "right"
export type Props = Merge<ContainerProps, {
	icon: (Icon.Name | () -> Icon.Name)?,
	label: Label,
	size: Size?,
	tone: Tone?,
	lit: (boolean | State<boolean> | () -> boolean)?,
	tooltip: (string | Message | Node | (() -> string) | false)?,
	tooltip_side: Side?,
	pin: pin.Pin?,
	[number]: Child,
}>

local function glyph_size(size: Size): number
	return (ui.theme.get(string.sub(GLYPH[size], 2)) :: number?) or if size == "sm" then 14 else 16
end

local M = {}

function M.placement(side: Side?): { [string]: any }?
	if side == nil or side == "top" then
		return nil
	end
	return { side = side, align = "center", offset = 6 }
end

function M.glyph_size(size: Size?): number
	return glyph_size(size or "md")
end

function M.IconButton(props: Props): Node
	local p = table.clone(props) :: any
	local size: Size = props.size or "md"
	p.variants = recipe { size = size, tone = props.tone, lit = (props.lit or false) :: any, pin = props.pin }
	p.size, p.tone, p.lit, p.icon, p.tooltip_side, p.pin = nil, nil, nil, nil, nil, nil
	if props.tooltip == false then
		p.tooltip = nil
	elseif props.tooltip == nil then
		local label: any = props.label
		p.tooltip = if type(label) == "string" then label elseif control.is_message(label) then label:get() else nil
	else
		p.tooltip = Tooltip.of(props.tooltip)
	end
	if p.tooltip then
		p.tooltip_placement = M.placement(props.tooltip_side)
	end
	local icon = props.icon
	if icon ~= nil and p[1] == nil then
		local name: Icon.Name | () -> Icon.Name = icon
		p[1] = Icon { name = name, size = glyph_size(size) }
	end
	return ui.button(p)
end

return M
