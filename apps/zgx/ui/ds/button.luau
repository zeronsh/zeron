-- Buttons, as Zeron's are: 8-point corners (6 small) unless `shape =
-- "pill"`. `Button { "Continue", on_click = … }` is the primary; `tone`
-- picks its weight (`danger` for a confirm that can't be taken back),
-- `size` its height (`xs`, a header's or a bar's, the panel controls' 24). An icon goes beside the text as a
-- child (`ds.Icon`); `icon = true` makes a square button of an icon alone
-- (give it a `label`). Every tone says its own hover and press: zgx's button
-- would otherwise lay its own pressed wash over the fill.

-- (`pin`: held in its hover or pressed face, for the styleguide: ds/pin.)
local pin = require("@self/pin")
local control = require("@self/control")

local recipe = pin.variants {
	base = {
		items = "center",
		justify = "center",
		gap = "$space.2",
		font = "$font.sans",
		weight = "$font.weight.medium",
		cursor = "pointer",
		focus = control.ring,
		disabled = control.DISABLED,
	},
	variants = {
		tone = {
			primary = {
				bg = "$zeron.primary.bg",
				color = "$zeron.primary.text",
				hover = { bg = "$zeron.primary.hover" },
				active = { bg = "$zeron.primary.active" },
				-- Not yet the way on: the quiet fill, so it never outweighs
				-- what can be used beside it.
				disabled = {
					opacity = "$zeron.disabled",
					cursor = "default",
					bg = "$zeron.secondary.bg",
					color = "$text.primary",
				},
			},
			secondary = {
				bg = "$zeron.secondary.bg",
				color = "$text.primary",
				hover = control.WASH_FILL,
				active = { bg = "$zeron.secondary.active" },
			},
			ghost = {
				bg = "transparent",
				color = "$text.secondary",
				hover = { bg = "$zeron.secondary.bg", color = "$text.primary" },
				active = { bg = "$zeron.secondary.hover", color = "$text.primary" },
			},
			accent = {
				bg = "$accent",
				color = "$accent.text",
				hover = { bg = "$accent.hover" },
				active = { bg = "$zeron.accent.active" },
			},
			danger = {
				bg = "$zeron.destructive.bg",
				color = "$zeron.destructive.text",
				hover = { bg = "$zeron.destructive.hover" },
				active = { bg = "$zeron.destructive.active" },
			},
		},
		size = {
			-- A header's or a bar's: the panel's controls' height (its icon
			-- buttons', its chips'), their padding and corner.
			xs = { h = control.SCALE.xs, px = "$zeron.space.tight", rounded = control.SCALE_RADIUS.xs, text_size = "$font.size.sm" },
			sm = { h = control.SCALE.sm, px = "$zeron.space.snug", rounded = control.SCALE_RADIUS.sm, text_size = "$font.size.sm" },
			md = { h = control.SCALE.md, px = "$space.3", rounded = control.SCALE_RADIUS.md, text_size = "$font.size.md" },
			lg = { h = control.SCALE.lg, px = "$space.5", rounded = control.SCALE_RADIUS.lg, text_size = "$font.size.lg" },
		},
		shape = { rounded = {}, pill = {} },
		icon = { [true] = {}, [false] = {} },
	},
	compound = {
		{ shape = "pill", rounded = "$radius.full" },
		{ icon = true, size = "xs", w = control.SCALE.xs, px = 0 },
		{ icon = true, size = "sm", w = control.SCALE.sm, px = 0 },
		{ icon = true, size = "md", w = control.SCALE.md, px = 0 },
		{ icon = true, size = "lg", w = control.SCALE.lg, px = 0 },
	},
	defaults = { tone = "primary", size = "md", shape = "rounded", icon = false },
}

export type Tone = "primary" | "secondary" | "ghost" | "accent" | "danger"
export type Size = "xs" | "sm" | "md" | "lg"
export type Shape = "rounded" | "pill"
export type Props = Merge<ContainerProps, {
	tone: Tone?,
	size: Size?,
	shape: Shape?,
	icon: boolean?,
	-- Working (a value, a state or a function): a spinner in the label's place, the
	-- label kept (unseen) so the button holds its width, and clicks ignored.
	-- Never "Saving…".
	busy: (boolean | State<boolean> | () -> boolean)?,
	pin: pin.Pin?,
	[number]: Child,
}>

local INK: { [string]: string } = {
	primary = "$zeron.primary.text",
	secondary = "$text.primary",
	ghost = "$text.secondary",
	accent = "$accent.text",
	danger = "$zeron.destructive.text",
}
local SPIN: { [string]: number } = { xs = 12, sm = 12, md = 14, lg = 16 }

local status = require("@self/status")
local Tooltip = require("@self/tooltip")
local icon_button = require("@self/icon_button")

return function(props: Props): Node
	local p = table.clone(props) :: any
	p.variants = recipe { tone = props.tone, size = props.size, shape = props.shape, icon = props.icon, pin = props.pin }
	p.tone, p.size, p.shape, p.icon, p.busy, p.tooltip_side, p.pin = nil, nil, nil, nil, nil, nil, nil
	if props.tooltip ~= nil then
		p.tooltip = Tooltip.of(props.tooltip)
	end
	if p.tooltip and (props :: any).tooltip_side ~= nil and p.tooltip_placement == nil then
		p.tooltip_placement = icon_button.placement((props :: any).tooltip_side)
	end
	local given = props.busy
	if given == nil then
		return ui.button(p)
	end
	local function busy(): boolean
		return control.value(given) == true
	end
	local label: { [any]: any } = {
		items = "center",
		gap = "$space.2",
		opacity = function(): number
			return if busy() then 0 else 1
		end,
	}
	for i, child in ipairs(props :: any) do
		label[i] = child
		p[i] = nil
	end
	p.relative = true
	p[1] = ui.row(label)
	p[2] = ui.row {
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		items = "center",
		justify = "center",
		pointer_events = "none",
		ui.show(busy, status.Spinner { size = SPIN[props.size or "md"], ink = INK[props.tone or "primary"] }),
	}
	local click = props.on_click
	if click then
		p.on_click = function(...)
			if not busy() then
				click(...)
			end
		end
	end
	return ui.button(p)
end
