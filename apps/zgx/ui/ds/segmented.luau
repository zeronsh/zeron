-- A segmented control: one of a few options, in a filled track with a flat
-- thumb that springs to the chosen one, each segment as wide as its label
-- (the thumb taking the chosen one's place and width). For a choice of two or three
-- that sits beside other controls (a title bar's), where a switch needs a
-- label to say what it means.
-- `Segmented { value = state, options = { { value = false, label = "Light" }, { value = true, label = "Dark" } } }`.

-- (`pin`: held in a face, for the styleguide: ds/pin.)
local pin = require("@self/pin")

-- (A label may be a message, `ui.t`, drawn as it is.)

export type Option = { value: any, label: string | Message | () -> string }
export type Props = {
	value: State<any>,
	options: { Option },
	segment: number?,
	fill: boolean?,
	id: string?,
	label: Label?,
	-- Every segment held in its hover face, for the styleguide (ds/pin): the
	-- ones not chosen come up, the chosen one has no face of its own.
	pin: pin.Pin?,
	-- Out of reach (a value, a state or a function): the track dims to
	-- `$zeron.disabled` and takes no click, key or focus.
	disabled: (boolean | State<boolean> | () -> boolean)?,
}

-- The track's corner (the thumb's is this less its inset).
local TRACK_RADIUS = "$radius.md"

-- A segment's ink: the chosen one's full; the others quieter, coming up
-- under the pointer. On the segment, so its label takes it (a hover there
-- can restyle it; a colour on the label itself couldn't).
local motion = require("@self/motion")
local control = require("@self/control")
local Text = require("@self/text")

local recipe = pin.variants {
	base = {
		cursor = "pointer",
		rounded = "$radius.sm",
		focus = control.ring,
		disabled = { cursor = "default" },
	},
	variants = {
		chosen = {
			[true] = { color = "$text.primary" },
			[false] = { color = "$text.secondary", hover = control.INK_UP },
		},
	},
	defaults = { chosen = false },
}

return function(props: Props): Node
	local height = control.SCALE.sm
	local value = props.value
	local fixed = props.segment
	local PAD = ui.theme.get("zeron.space.hair") :: number
	local function off(): boolean
		return control.value(props.disabled) == true
	end
	local index = ui.computed(function(): number
		local v = value:get()
		for i, option in props.options do
			if option.value == v then
				return i - 1
			end
		end
		return 0
	end)
	local segments: { Node } = {}
	local refs: { any } = {}
	for _, option in props.options do
		local function chosen(): boolean
			return value:get() == option.value
		end
		local ref = ui.ref()
		table.insert(refs, ref)
		table.insert(
			segments,
			ui.div {
				ref = ref,
				role = "radio",
				checked = chosen,
				focusable = if props.disabled then (function(): boolean
					return not off()
				end) :: any else true,
				variants = recipe { chosen = chosen, pin = props.pin },
				w = if props.fill then nil else fixed,
				grow = if props.fill then 1 else nil,
				basis = if props.fill then 0 else nil,
				min_w = if props.fill then 0 else nil,
				px = if fixed or props.fill then nil else "$space.3",
				shrink = if props.fill then 1 else 0,
				h_full = true,
				items = "center",
				justify = "center",
				on_click = function()
					if not off() then
						value:set(option.value)
					end
				end,
				on_key = function(e)
					if (e.key == " " or e.key == "Enter") and not off() then
						value:set(option.value)
						return true
					end
					return control.note_arrow(e)
				end,
				-- Arrowing onto a segment chooses it, as a radio group's does
				-- (the track is one Tab stop: its focus group moves by arrows).
				on_focus = function()
					if control.arrowed() and not off() and value:peek() ~= option.value then
						value:set(option.value)
					end
				end,
				Text {
					option.label,
					literal = true,
					style = "caption_strong",
					tone = "inherit",
				},
			}
		)
	end
	local function width(i: number): number
		return refs[i].width or 0
	end
	local function measured(): boolean
		for i in refs do
			if width(i) <= 0 then
				return false
			end
		end
		return true
	end
	local SPRING: SpringOptions = motion.SPRINGS.control
	local track: ContainerProps = {
		role = "radiogroup",
		id = props.id,
		label = props.label,
		-- One Tab stop, landing on the chosen segment; the arrows move
		-- between them (ds/radio's group does the same).
		focus_group = "horizontal",
		h = height,
		shrink = 0,
		disabled = props.disabled,
		opacity = control.faded(props.disabled),
		-- Its width: the column's (filling), else its segments' and its
		-- inset each side, so nothing stretches it past them.
		w_full = props.fill or nil,
		w = if props.fill
			then nil
			elseif fixed then fixed * #props.options + PAD * 2
			else function(): number?
				if not measured() then
					return nil
				end
				local sum = PAD * 2
				for i in refs do
					sum += width(i)
				end
				return sum
			end,
		relative = true,
		bg = "$zeron.secondary.bg",
		ui.show(
			measured,
			ui.div {
				id = if props.id then `{props.id}-thumb` else nil,
				absolute = true,
				left = PAD,
				top = PAD,
				h = function(): number
					return (height :: number) - PAD * 2
				end,
				rounded = control.nested(TRACK_RADIUS, PAD),
				bg = "$zeron.segmented.thumb",
				w = motion.spring(ui.computed(function(): number
					return width(index:get() + 1)
				end), SPRING),
				x = motion.spring(ui.computed(function(): number
					local x = 0
					for i = 1, index:get() do
						x += width(i)
					end
					return x
				end), SPRING),
			}
		),
		table.unpack(segments),
	}
	control.contain(track, { radius = TRACK_RADIUS, inset = "$zeron.space.hair" })
	return ui.row(track)
end
