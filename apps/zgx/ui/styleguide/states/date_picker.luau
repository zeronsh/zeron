-- Date picker's states: with its time and a day alone, each with a day
-- chosen, nothing chosen yet, and the days before now shut. Today wears
-- its dot in every one.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

-- Tomorrow at 9 on this Mac's clock.
local function tomorrow_at_nine(): number
	local d = os.date("*t", os.time()) :: any
	return os.time { year = d.year, month = d.month, day = d.day + 1, hour = 9, min = 0, sec = 0 }
end

local function now(): number
	return os.time()
end

local KINDS = {
	{ label = "with its time", time = true, h = 300 },
	{ label = "a day alone", time = false, h = 250 },
}

-- Each picker's own value: a day chosen, nothing, a day chosen from now on.
local values: { State<number?> } = {}
for i = 1, #KINDS * 3 do
	local start: number? = if i % 3 == 2 then nil else tomorrow_at_nine()
	table.insert(values, ui.state(`sg_date_picker_value_{i}`, start))
end

return function(): { Child }
	local rows: { any } = {}
	for k, kind in KINDS do
		local function picker(n: number, min: (() -> number)?): Node
			local i = (k - 1) * 3 + n
			-- (Room between pickers: the matrix's cells have none.)
			return ui.column {
				w_full = true,
				pr = "$space.4",
				ds.DatePicker {
					id = `sg-date-picker-{i}`,
					value = values[i],
					time = kind.time,
					min = min,
				},
			}
		end
		table.insert(rows, {
			label = kind.label,
			h = kind.h,
			cells = { picker(1), picker(2), picker(3, now) },
		})
	end
	return {
		specimen.Set {
			id = "states-date-picker-1",
			specimen.Matrix {
				columns = { "chosen", "nothing chosen", "before now shut" },
				rows = rows,
				cell_w = 300,
				label_w = 110,
			},
		},
	}
end
