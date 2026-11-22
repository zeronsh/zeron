local control = require("@self/control")
local Text = require("@self/text")
local motion = require("@self/motion")

export type Option = { value: any, label: string | Message, description: (string | Message)?, disabled: boolean? }
export type Props = {
	value: State<any>,
	options: { Option },
	direction: ("column" | "row")?,
	label: Label?,
	-- Out of reach (a value, a state or a function, followed).
	disabled: (boolean | State<boolean> | () -> boolean)?,
	on_change: ((value: any) -> ())?,
}

local DOT = 16

local Radio = ui.component(function(props: { option: Option, value: State<any>, on_choose: (v: any) -> () }): Node
	local option = props.option
	local hovered = ui.use_state(false)
	local edge_hover = "$zeron.field.edge_hover"
	local function chosen(): boolean
		return props.value:get() == option.value
	end
	return ui.row {
		role = "radio",
		checked = chosen,
		label = option.label,
		focusable = not option.disabled,
		disabled = option.disabled,
		opacity = if option.disabled then "$zeron.disabled" else nil,
		cursor = if option.disabled then nil else "pointer",
		gap = "$space.2",
		items = "start",
		rounded = "$radius.sm",
		focus = control.ring,
		on_hover = function(inside: boolean)
			hovered:set(inside)
		end,
		on_click = function()
			props.on_choose(option.value)
		end,
		on_key = control.note_arrow,
		on_focus = function()
			-- Arrowing onto an option chooses it, as a native group does.
			if control.arrowed() and not chosen() then
				props.on_choose(option.value)
			end
		end,
		ui.div {
			pt = control.GLYPH_DROP,
			shrink = 0,
			ui.div {
				w = DOT,
				h = DOT,
				rounded = "$radius.full",
				border = control.HAIRLINE,
				items = "center",
				justify = "center",
				bg = function()
					return if chosen() then "$zeron.check.on" else "$zeron.check.bg"
				end,
				border_color = function()
					if chosen() then
						return "$zeron.check.on"
					end
					return if hovered:get() then edge_hover else "$zeron.check.edge"
				end,
				ui.div {
					w = control.DOT.md,
					h = control.DOT.md,
					rounded = "$radius.full",
					bg = "$zeron.check.mark",
					scale = motion.spring(ui.computed(function(): number
						return if chosen() then 1 else 0
					end), motion.SPRINGS.mark),
				},
			},
		},
		ui.column {
			gap = "$zeron.space.hair",
			min_w = 0,
			grow = 1,
			Text {
				option.label,
				literal = true,
				style = "body",
				wrap = true,
			},
			if option.description
				then Text {
					option.description,
					literal = true,
					style = "caption",
					tone = "tertiary",
					wrap = true,
				}
				else nil,
		},
	}
end)

return function(props: Props): Node
	local function choose(v: any)
		if props.value:peek() == v then
			return
		end
		props.value:set(v)
		if props.on_change then
			props.on_change(v)
		end
	end
	local items: { Node } = {}
	for _, option in props.options do
		table.insert(items, Radio { option = option, value = props.value, on_choose = choose })
	end
	local row = props.direction == "row"
	return ui.column {
		role = "radiogroup",
		label = props.label,
		focus_group = if row then "horizontal" else "vertical",
		direction = if row then "row" else "column",
		gap = if row then "$space.5" else "$space.3",
		-- (Followed: a value, a state or a function.)
		disabled = props.disabled :: any,
		opacity = control.faded(props.disabled),
		table.unpack(items),
	}
end
