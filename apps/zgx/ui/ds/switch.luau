local control = require("@self/control")

export type Props = {
	value: State<boolean>,
	label: Label?,
	disabled: Props_disabled,
	on_change: ((on: boolean) -> ())?,
}

local motion = require("@self/motion")

local W, H, KNOB, INSET = 40, 24, 18, 3

return function(props: Props): Node
	local value = props.value
	local function flip()
		if control.value(props.disabled) then
			return
		end
		value:toggle()
		if props.on_change then
			props.on_change(value:peek())
		end
	end
	return ui.div {
		role = "switch",
		checked = value,
		label = props.label,
		disabled = props.disabled,
		dim = control.dim(props.disabled),
		focusable = function(): boolean
			return not control.value(props.disabled)
		end,
		cursor = function(): any
			return if control.value(props.disabled) then "default" else "pointer"
		end,
		focus = { outline = 1, outline_offset = 1, outline_color = "$focus.ring" },
		on_click = flip,
		on_key = function(e)
			if control.value(props.disabled) then
				return false
			end
			if e.key == " " or e.key == "Enter" then
				flip()
				return true
			end
			return false
		end,
		w = W,
		h = H,
		shrink = 0,
		relative = true,
		rounded = "$radius.full",
		bg = ui.tween(value, { from = "$zeron.switch.track", to = "$zeron.switch.on", duration = 180 }),
		ui.div {
			id = "switch-knob",
			absolute = true,
			left = INSET,
			top = INSET,
			w = KNOB,
			h = KNOB,
			rounded = "$radius.full",
			bg = "$zeron.switch.knob",
			shadow = "$zeron.switch.knob_lift",
			x = motion.spring(value, { from = 0, to = W - KNOB - INSET * 2, stiffness = 420, damping = 30 }),
		},
	}
end
