local Icon = require("@self/icon")
local control = require("@self/control")
local field = require("@self/field")
local locale = require("@self/locale")
local EditorMenu = require("@self/editor_menu")

export type Props = {
	value: State<number>,
	min: number?,
	max: number?,
	step: number?,
	decimals: number?,
	unit: (string | Message)?,
	zero_label: (string | () -> string)?,
	label: (string | Message)?,
	hint: (string | Message)?,
	name: (string | Message)?,
	size: control.Size?,
	-- Out of reach (a value, a state or a function, followed by its frame).
	disabled: Props_disabled,
	on_change: ((v: number) -> ())?,
	w: number?,
}

return ui.component(function(props: Props): Node
	local size: control.Size = props.size or "md"
	local value = props.value
	local lo, hi = props.min or -math.huge, props.max or math.huge
	local step = props.step or 1
	local decimals = props.decimals or 0
	local focused = ui.use_state(false)
	local hovered = ui.use_state(false)

	local function fmt(v: number): string
		local zero = props.zero_label
		if zero ~= nil and v <= lo then
			return if type(zero) == "function" then zero() else zero
		end
		return string.format(`%.{decimals}f`, v)
	end
	local function set(v: number)
		local m = 10 ^ decimals
		v = math.clamp(math.floor(v * m + 0.5) / m, lo, hi)
		if v ~= value:peek() then
			value:set(v)
			if props.on_change then
				props.on_change(v)
			end
		end
	end

	local function stepper(icon: Icon.Name, label: string | Message, by: number): Node
		local at_end = function(): boolean
			local v = value:get()
			return if by < 0 then v <= lo else v >= hi
		end
		local box = control.H[size] - 6
		return ui.button {
			label = label,
			w = box,
			h = box,
			px = 0,
			py = 0,
			shrink = 0,
			justify = "center",
			rounded = control.nested(control.RADIUS[size], (control.H[size] - box) / 2),
			bg = "transparent",
			color = "$text.secondary",
			cursor = "pointer",
			focusable = false,
			hover = control.wash("$text.primary"),
			active = { bg = "$pressed", color = "$text.primary" },
			disabled = at_end,
			dim = at_end,
			opacity = function(): any
				return if at_end() then "$zeron.disabled" else 1
			end,
			on_click = function()
				set(value:peek() + by)
			end,
			Icon { name = icon, size = control.ICON[size] - 2 },
		}
	end

	local input_props = field.input({
		value = function()
			return fmt(value:get())
		end,
		label = props.label or props.name or "",
		inputmode = "decimal",
		select_on_focus = true,
		align = "center",
		on_commit = function(text: string)
			local n = tonumber(text)
			if n then
				set(n)
			else
				value:set(value:peek())
			end
		end,
		on_key = function(e)
			local big = if e.shift then 10 else 1
			if e.key == "ArrowUp" then
				set(value:peek() + step * big)
				return true
			elseif e.key == "ArrowDown" then
				set(value:peek() - step * big)
				return true
			elseif e.key == "PageUp" then
				set(value:peek() + step * 10)
				return true
			elseif e.key == "PageDown" then
				set(value:peek() - step * 10)
				return true
			end
			return false
		end,
	}, size, focused)
	input_props.tabular = true
	input_props.role = "spinbutton"
	local input = ui.input(EditorMenu.on(input_props))

	local box = field.frame {
		size = size,
		focused = focused,
		hovered = hovered,
		px = "$zeron.space.hair",
		gap = "$zeron.space.hair",
		w_full = true,
		stepper("minus", locale.t("ds.stepper.decrease"), -step),
		input,
		if props.unit
			then ui.text { props.unit, shrink = 0, text_size = control.TEXT[size], color = "$text.tertiary", pr = "$space.1" }
			else nil,
		stepper("plus", locale.t("ds.stepper.increase"), step),
	}
	return field.wrap {
		label = props.label,
		hint = props.hint,
		size = size,
		box = box,
		disabled = props.disabled,
		w = props.w or (if props.unit then 140 else 112),
	}
end)
