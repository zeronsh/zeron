-- Select, slider and stepper's states: a select chosen, waiting, with a
-- glyph, invalid and disabled at each size; a slider empty to full and
-- disabled; a stepper at rest, at its end, with a unit and disabled.
local Select = require("@ds/select")
local Slider = require("@ds/slider")
local NumberStepper = require("@ds/stepper")
local specimen = require("@styleguide/doc/specimen")

local SIZES = { "sm", "md", "lg" }

local merge = ui.state("sg_choices_merge", "squash")
local editor = ui.state("sg_choices_editor", nil :: string?)
local appearance = ui.state("sg_choices_appearance", "dark")
local low = ui.state("sg_choices_low", 0)
local mid = ui.state("sg_choices_mid", 40)
local high = ui.state("sg_choices_high", 100)
local scale_low = ui.state("sg_choices_scale_low", 75)
local scale = ui.state("sg_choices_scale", 100)
local scale_high = ui.state("sg_choices_scale_high", 150)
local agents = ui.state("sg_choices_agents", 4)
local least = ui.state("sg_choices_least", 1)
local timeout = ui.state("sg_choices_timeout", 30)

local MERGE: { Select.Option } = {
	{ value = "merge", label = "Merge commit" },
	{ value = "squash", label = "Squash" },
	{ value = "rebase", label = "Rebase" },
}
local EDITORS: { Select.Option } = {
	{ value = "zed", label = "Zed" },
	{ value = "cursor", label = "Cursor" },
}
local APPEARANCE: { Select.Option } = {
	{ value = "system", label = "Match system", icon = "monitor" },
	{ value = "dark", label = "Dark", icon = "moon" },
}
local MARKS = { { value = 75, label = "75" }, { value = 100, label = "100" }, { value = 150, label = "150" } }

local function percent(v: number): string
	return `{math.floor(v)}%`
end

-- A slider row: empty, part way, full, disabled, each with `extra`'s props.
local function sliders(label: string, states: { State<number> }, extra: { [string]: any }, h: number?): any
	local cells: { Child } = {}
	for i, value in { states[1], states[2], states[3], states[2] } do
		local p: { [string]: any } = { value = value, width = "md", disabled = if i == 4 then true else nil }
		for k, v in extra do
			p[k] = v
		end
		table.insert(cells, Slider(p :: any))
	end
	return { label = label, h = h, cells = cells }
end

return function(): { Child }
	local selects: { any } = {}
	for _, size in SIZES do
		local s = size :: any
		table.insert(selects, {
			label = size,
			h = 72,
			cells = {
				Select { value = merge, options = MERGE, name = "Merge with", size = s, width = "md" },
				Select {
					value = editor,
					options = EDITORS,
					name = "Open files in",
					placeholder = "Choose an editor",
					size = s,
					width = "md",
				},
				Select { value = appearance, options = APPEARANCE, name = "Appearance", size = s, width = "md" },
				Select {
					value = editor,
					options = EDITORS,
					name = "Editor",
					placeholder = "Required",
					error = "Choose one.",
					size = s,
					width = "md",
				},
				Select { value = merge, options = MERGE, name = "Merge with", disabled = true, size = s, width = "md" },
			},
		})
	end
	local slides: { any } = {
		sliders("plain", { low, mid, high }, { min = 0, max = 100, label = "Volume" }, 44),
		sliders("with its value", { low, mid, high }, { min = 0, max = 100, label = "Volume", format = percent }, 44),
		sliders(
			"with marks",
			{ scale_low, scale, scale_high },
			{ min = 75, max = 150, marks = MARKS, label = "Interface scale" }
		),
	}
	local steppers: { any } = {}
	for _, size in SIZES do
		local s = size :: any
		table.insert(steppers, {
			label = size,
			cells = {
				NumberStepper { value = agents, min = 1, max = 8, name = "Parallel agents", size = s },
				NumberStepper { value = least, min = 1, max = 8, name = "Parallel agents", size = s },
				NumberStepper { value = timeout, min = 5, max = 300, step = 5, unit = "s", name = "Timeout", size = s },
				NumberStepper { value = agents, min = 1, max = 8, name = "Parallel agents", disabled = true, size = s },
			},
		})
	end
	return {
		specimen.Set {
			id = "states-choices-1",
			specimen.Matrix {
				columns = { "chosen", "placeholder", "with a glyph", "invalid", "disabled" },
				rows = selects,
			},
		},
		specimen.Set {
			id = "states-choices-2",
			specimen.Matrix { columns = { "empty", "part way", "full", "disabled" }, rows = slides },
		},
		specimen.Set {
			id = "states-choices-3",
			specimen.Matrix { columns = { "rest", "at its end", "with a unit", "disabled" }, rows = steppers },
		},
	}
end
