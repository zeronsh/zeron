export type Props = {
	-- On or off: a state it flips, or a value or a function it shows (the
	-- caller's `on_change` then turns it).
	value: State<boolean> | boolean | () -> boolean,
	-- What assistive technology calls it.
	label: Label?,
	on_change: ((on: boolean) -> ())?,
	-- Out of reach (a value, a state or a function): it dims to
	-- `$zeron.disabled` and takes no click, key or focus.
	disabled: (boolean | State<boolean> | () -> boolean)?,
	-- md, a settings row's (40 by 24, the default); sm, a menu's or a
	-- palette row's (30 by 18), where a md one would crowd the line.
	size: ("sm" | "md")?,
}

local motion = require("@self/motion")
local control = require("@self/control")

-- Focused from the keys, control.ring, outside the track: inside, the
-- accent track would swallow it while on.
local recipe = ui.variants {
	base = {
		focus = control.ring,
		disabled = { cursor = "default" },
	},
}

-- Each size's track (w by h), knob, and the knob's inset in the track.
local SIZE = {
	md = { w = 40, h = 24, knob = 18, inset = 3 },
	sm = { w = 30, h = 18, knob = 14, inset = 2 },
}

return function(props: Props): Node
	local given: any = props.value
	-- (A state it flips; a value or a function it reads.)
	local state: State<boolean>? = if type(given) == "table" or type(given) == "userdata" then given else nil
	local value: any = state or ui.computed(function(): boolean
		return control.value(given) == true
	end)
	local size = SIZE[props.size or "md"]
	local W: number, H: number, KNOB: number, INSET: number = size.w, size.h, size.knob, size.inset
	local function off(): boolean
		return control.value(props.disabled) == true
	end
	local function flip()
		if off() then
			return
		end
		local v = not value:peek()
		if state then
			state:set(v)
		end
		if props.on_change then
			props.on_change(v)
		end
	end
	return ui.div {
		role = "switch",
		checked = value,
		label = props.label,
		focusable = if props.disabled then (function(): boolean
			return not off()
		end) :: any else true,
		cursor = "pointer",
		variants = recipe {},
		disabled = props.disabled,
		opacity = control.faded(props.disabled),
		on_click = flip,
		on_key = function(e)
			if (e.key == " " or e.key == "Enter") and not off() then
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
		bg = ui.tween(value, motion.timed({ from = "$zeron.switch.track", to = "$zeron.switch.on" }, "base")),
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
			x = motion.spring(value, motion.sprung({ from = 0, to = W - KNOB - INSET * 2 }, "control")),
		},
	}
end
