-- A segmented control: one of a few options, in a filled track with a flat
-- thumb that springs to the chosen one, each segment as wide as its label
-- (the thumb taking the chosen one's place and width). For a choice of two or three
-- that sits beside other controls (a title bar's), where a switch needs a
-- label to say what it means.
-- `Segmented { value = state, options = { { value = false, label = "Light" }, { value = true, label = "Dark" } } }`.

-- (A label may be a message, `ui.t`, drawn as it is.)
-- (`pin`: held in a face, for the styleguide: ds/pin.)
local pin = require("@self/pin")

export type Option = { value: any, label: string | Message | () -> string }
export type Props = {
	-- Every segment held in its hover face, for the styleguide (ds/pin).
	pin: pin.Pin?,
	value: State<any>,
	options: { Option },
	segment: number?,
	fill: boolean?,
	id: string?,
	label: Label?,
}

local H = 26
local TRACK_RADIUS = "$radius.md"

local motion = require("@self/motion")
local control = require("@self/control")

local recipe = pin.variants {
	base = {
		cursor = "pointer",
		rounded = "$radius.sm",
		focus = { outline = 1, outline_offset = -1, outline_color = "$focus.ring" },
	},
	variants = {
		chosen = {
			[true] = { color = "$text.primary" },
			[false] = { color = "$text.secondary", hover = { color = "$text.primary" } },
		},
	},
	defaults = { chosen = false },
}

return function(props: Props): Node
	local value = props.value
	local fixed = props.segment
	local PAD = ui.theme.get("zeron.space.hair") :: number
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
				focusable = true,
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
					value:set(option.value)
				end,
				on_key = function(e)
					if e.key == " " or e.key == "Enter" then
						value:set(option.value)
						return true
					end
					return false
				end,
				ui.text {
					option.label,
					literal = true,
					text_size = "$font.size.sm",
					weight = "$font.weight.medium",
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
	local SPRING: SpringOptions = { stiffness = 380, damping = 30 }
	local track: ContainerProps = {
		role = "radiogroup",
		id = props.id,
		label = props.label,
		h = H,
		shrink = 0,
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
				h = H - PAD * 2,
				rounded = ui.raw(control.nest(TRACK_RADIUS, PAD), "the track's corner less the thumb's inset: concentric"),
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
