local control = require("@self/control")
local locale = require("@self/locale")
local Text = require("@self/text")
local motion = require("@self/motion")

export type Props = {
	value: State<number>,
	min: number?,
	max: number?,
	step: number?,
	marks: { { value: number, label: (string | Message)? } }?,
	label: (string | Message)?,
	format: ((v: number) -> string)?,
	-- Out of reach (a value, a state or a function, followed).
	disabled: (boolean | State<boolean> | () -> boolean)?,
	on_change: ((v: number) -> ())?,
	w: number?,
	w_full: boolean?,
	grow: number?,
}

local TRACK, KNOB = 4, 16
-- A mark on the groove: under the fill and the knob.
local TICK_OPACITY = 0.7

return ui.component(function(props: Props): Node
	local value = props.value
	local lo, hi = props.min or 0, props.max or 1
	local step = props.step
	local hovered = ui.use_state(false)
	local held = ui.use_state(false)
	local focused = ui.use_state(false)
	local track = ui.ref()
	local function off(): boolean
		return control.value(props.disabled) == true
	end

	local function fraction(): number
		return math.clamp((value:get() - lo) / (hi - lo), 0, 1)
	end
	local function snap(v: number): number
		v = math.clamp(v, lo, hi)
		local marks = props.marks
		if marks and #marks > 0 and not step then
			local best, dist = v, math.huge
			for _, m in marks do
				local d = math.abs(m.value - v)
				if d < dist then
					best, dist = m.value, d
				end
			end
			return best
		end
		if step then
			v = lo + math.floor((v - lo) / step + 0.5) * step
		end
		return math.clamp(v, lo, hi)
	end
	local function set(v: number)
		v = snap(v)
		if v ~= value:peek() then
			value:set(v)
			if props.on_change then
				props.on_change(v)
			end
		end
	end
	local function at(local_x: number)
		local w = track.width or 1
		local usable = math.max(1, w - KNOB)
		set(lo + math.clamp((local_x - KNOB / 2) / usable, 0, 1) * (hi - lo))
	end
	local unit = step or (hi - lo) / 100

	local function knob_x(): number
		local w = track.width or 0
		return fraction() * math.max(0, w - KNOB)
	end

	local marks: { Node } = {}
	for _, m in props.marks or {} do
		local f = math.clamp((m.value - lo) / (hi - lo), 0, 1)
		table.insert(
			marks,
			ui.div {
				absolute = true,
				top = (KNOB - TRACK) / 2 + TRACK / 2 - 2,
				w = control.DOT.xs,
				h = control.DOT.xs,
				rounded = "$radius.full",
				x = function()
					return KNOB / 2 - 2 + f * math.max(0, (track.width or 0) - KNOB)
				end,
				bg = function()
					return if fraction() >= f then "$zeron.check.mark" else "$text.tertiary"
				end,
				opacity = TICK_OPACITY,
				pointer_events = "none",
			}
		)
	end

	local groove = ui.div {
		ref = track,
		role = "slider",
		value = value,
		min = lo,
		max = hi,
		step = step,
		value_text = function(): string
			local v = value:get()
			return if props.format then props.format(v) else tostring(v)
		end,
		on_change = set,
		label = function()
			local v = value:get()
			local said = if props.format then props.format(v) else tostring(v)
			return if props.label then locale.s("ds.slider.name_value", { name = control.text(props.label) or "", value = said }) else said
		end,
		focusable = (function(): boolean
			return not off()
		end) :: any,
		relative = true,
		h = KNOB,
		w_full = true,
		cursor = (function(): string?
			return if off() then nil else "pointer"
		end) :: any,
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		on_press = function(e)
			if off() then
				return
			end
			held:set(true)
			focused:set(false)
			at(e.local_x)
		end,
		on_pointer_move = function(e)
			if held:peek() then
				at(e.local_x)
			end
		end,
		on_release = function()
			held:set(false)
		end,
		on_key = function(e)
			if off() then
				return false
			end
			focused:set(true)
			local big = if e.shift then 10 else 1
			if e.key == "ArrowRight" or e.key == "ArrowUp" then
				set(value:peek() + unit * big)
			elseif e.key == "ArrowLeft" or e.key == "ArrowDown" then
				set(value:peek() - unit * big)
			elseif e.key == "PageUp" then
				set(value:peek() + unit * 10)
			elseif e.key == "PageDown" then
				set(value:peek() - unit * 10)
			elseif e.key == "Home" then
				set(lo)
			elseif e.key == "End" then
				set(hi)
			else
				return false
			end
			return true
		end,
		focus = {},
		on_blur = function()
			focused:set(false)
		end,
		ui.div {
			absolute = true,
			left = KNOB / 2,
			right = KNOB / 2,
			top = (KNOB - TRACK) / 2,
			h = TRACK,
			rounded = "$radius.full",
			bg = "$zeron.switch.track",
			pointer_events = "none",
		},
		ui.div {
			absolute = true,
			left = KNOB / 2,
			top = (KNOB - TRACK) / 2,
			h = TRACK,
			rounded = "$radius.full",
			bg = "$zeron.switch.on",
			pointer_events = "none",
			w = function()
				return knob_x()
			end,
		},
		table.unpack(marks),
	}
	local ring = control.ring_when(function()
		return focused:get()
	end)
	local knob = ui.div {
		outline = ring.outline,
		outline_offset = ring.outline_offset,
		outline_color = ring.outline_color,
		absolute = true,
		left = 0,
		top = 0,
		w = KNOB,
		h = KNOB,
		rounded = "$radius.full",
		bg = "$zeron.switch.knob",
		shadow = "$zeron.switch.knob_lift",
		-- A hairline, so the white knob holds its edge on a pale window.
		border = control.HAIRLINE,
		border_color = "$border.subtle",
		pointer_events = "none",
		x = knob_x,
		scale = motion.spring(ui.computed(function(): number
			return if held:get() then 1.15 elseif hovered:get() then 1.08 else 1
		end), motion.SPRINGS.control),
	}

	local labels: Node? = nil
	if props.marks and #props.marks > 0 then
		local texts: { Node } = {}
		for _, m in props.marks do
			if m.label then
				local f = math.clamp((m.value - lo) / (hi - lo), 0, 1)
				table.insert(
					texts,
					ui.row {
						absolute = true,
						top = 0,
						left = 0,
						w = 0,
						justify = "center",
						x = function()
							return KNOB / 2 + f * math.max(0, (track.width or 0) - KNOB)
						end,
						Text {
							m.label,
							style = "footnote",
							shrink = 0,
							tabular = true,
							color = function()
								return if value:get() == m.value then "$text.secondary" else "$text.tertiary"
							end,
						},
					}
				)
			end
		end
		labels = ui.div { relative = true, h = 14, w_full = true, table.unpack(texts) }
	end

	local body = ui.column {
		relative = true,
		grow = 1,
		min_w = 0,
		gap = "$space.1",
		ui.div { relative = true, w_full = true, groove, knob },
		labels,
	}
	return ui.row {
		gap = "$space.3",
		items = "start",
		w = if props.w_full or props.grow then nil else (props.w or 240),
		w_full = props.w_full,
		grow = props.grow,
		disabled = props.disabled :: any,
		opacity = control.faded(props.disabled),
		body,
		if props.format
			then ui.text {
				function()
					return (props.format :: (number) -> string)(value:get())
				end,
				shrink = 0,
				min_w = 36,
				align = "right",
				tabular = true,
				text_size = "$font.size.sm",
				line_height = KNOB,
				color = "$text.secondary",
			}
			else nil,
	}
end)
