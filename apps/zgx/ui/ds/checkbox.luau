local motion = require("@self/motion")
local control = require("@self/control")
local Text = require("@self/text")

export type Props = {
	value: State<boolean> | () -> boolean,
	mixed: (State<boolean> | () -> boolean)?,
	on_change: ((on: boolean) -> ())?,
	label: (string | Message | () -> string)?,
	description: (string | Message)?,
	-- Out of reach (a value, a state or a function, followed).
	disabled: (boolean | State<boolean> | () -> boolean)?,
	-- Its accessible name when it has no label.
	name: Label?,
}

local BOX = 16

local function box(on: () -> boolean, mixed: () -> boolean, hovered: () -> boolean): Node
	local filled = ui.computed(function(): boolean
		return on() or mixed()
	end)
	local edge_hover = "$zeron.field.edge_hover"
	return ui.div {
		w = BOX,
		h = BOX,
		shrink = 0,
		relative = true,
		rounded = "$radius.sm",
		border = control.HAIRLINE,
		bg = function()
			return if filled:get() then "$zeron.check.on" else "$zeron.check.bg"
		end,
		border_color = function()
			if filled:get() then
				return "$zeron.check.on"
			end
			return if hovered() then edge_hover else "$zeron.check.edge"
		end,
		color = "$zeron.check.mark",
		items = "center",
		justify = "center",
		ui.div {
			absolute = true,
			left = 0,
			top = 0,
			w = BOX - 2,
			h = BOX - 2,
			items = "center",
			justify = "center",
			opacity = ui.tween(ui.computed(function(): number
				return if on() and not mixed() then 1 else 0
			end), motion.step("fast")),
			scale = motion.spring(ui.computed(function(): number
				return if on() and not mixed() then 1 else 0.5
			end), motion.SPRINGS.mark),
			ui.svg {
				src = `code:{require("@ds/icon_svgs").check}`,
				w = 12,
				h = 12,
				tint = "currentColor",
			},
		},
		ui.div {
			absolute = true,
			left = 3,
			top = 6,
			w = 8,
			h = 2,
			rounded = "$radius.full",
			bg = "$zeron.check.mark",
			opacity = ui.tween(ui.computed(function(): number
				return if mixed() then 1 else 0
			end), motion.step("fast")),
			scale = motion.spring(ui.computed(function(): number
				return if mixed() then 1 else 0.4
			end), motion.SPRINGS.mark),
		},
	}
end

local function reader(v: any): () -> boolean
	if v == nil then
		return function()
			return false
		end
	elseif type(v) == "function" then
		return v
	end
	return function()
		return v:get()
	end
end

local Checkbox = ui.component(function(props: Props): Node
	local hovered = ui.use_state(false)
	local on = reader(props.value)
	local mixed = reader(props.mixed)
	local function off(): boolean
		return control.value(props.disabled) == true
	end
	local function flip()
		if off() then
			return
		end
		local next = if mixed() then true else not on()
		local v = props.value
		if type(v) ~= "function" then
			(v :: State<boolean>):set(next)
		end
		if props.on_change then
			props.on_change(next)
		end
	end
	local label = props.label
	local text: Node? = nil
	if label then
		text = ui.column {
			gap = "$zeron.space.hair",
			min_w = 0,
			grow = 1,
			Text {
				label,
				literal = true,
				style = "body",
				wrap = true,
			},
			if props.description
				then Text {
					props.description,
					literal = true,
					style = "caption",
					tone = "tertiary",
					wrap = true,
				}
				else nil,
		}
	end
	return ui.row {
		role = "checkbox",
		label = props.name or label,
		checked = on,
		focusable = (function(): boolean
			return not off()
		end) :: any,
		disabled = off,
		opacity = control.faded(props.disabled),
		cursor = (function(): string?
			return if off() then nil else "pointer"
		end) :: any,
		gap = "$space.2",
		items = "start",
		rounded = "$radius.sm",
		focus = control.ring,
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		on_click = flip,
		on_key = function(e)
			if e.key == " " then
				flip()
				return true
			end
			return false
		end,
		ui.div {
			-- (The label's line is 18: the box centred on it.)
			pt = if text then control.GLYPH_DROP else 0,
			shrink = 0,
			box(on, mixed, function()
				return hovered:get()
			end),
		},
		text,
	}
end)

return Checkbox
