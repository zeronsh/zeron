ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local DatePicker = require("@ds/date_picker")

local function at(y: number, m: number, d: number, h: number, mi: number): number
	local wall = os.time({ year = y, month = m, day = d, hour = h, min = mi, sec = 0 })
	local function offset(t: number): number
		return os.time(os.date("*t", t) :: any) - t
	end
	return wall - offset(wall - offset(wall))
end

local value = ui.state("dp_value", at(2026, 3, 10, 10, 0) :: number?)
local changes = ui.state("dp_changes", 0)
local demo = ui.state("dp_demo", false)

return ui.column {
	p = "$space.6",
	gap = "$space.4",
	bg = "$background",
	ui.presence(demo, function(on: boolean): Node
		return if on then require("@demos/date_picker").demo() else ui.div {}
	end),
	DatePicker {
		id = "dp",
		value = value,
		min = at(2026, 3, 5, 9, 20),
		on_change = function()
			changes:set(changes:peek() + 1)
		end,
	},
}
