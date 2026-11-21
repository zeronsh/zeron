-- Dropdowns for tests/dropdown_keys.test.luau: a plain list with rows out of
-- reach, the same behind a search and long enough to scroll, and a list with
-- a control under it.

ui.theme.strict("warn")
local ds = require("@ds")
local Dropdown = require("@ds/dropdown")
ds.setup()

local plain = ui.state("test_plain", nil :: string?)
local searched = ui.state("test_searched", nil :: string?)
local beside = ui.state("test_beside", nil :: string?)
local switched = ui.state("test_switched", false)
local acted = ui.state("test_acted", 0)
local folding = ui.state("test_folding", "two" :: string?)
local opened_out = ui.state("test_opened_out", false)

local PLAIN: { Dropdown.Item } = {
	{ value = "away", label = "Away", disabled = true, description = "Out of reach" },
	{ value = "alpha", label = "Alpha" },
	{ value = "gone", label = "Gone", disabled = true },
	{ value = "beta", label = "Beta" },
	{ value = "blue", label = "Blue moon" },
	{ value = "cedar", label = "Cedar" },
}
local TWO: { Dropdown.Item } = { { value = "one", label = "One" }, { value = "two", label = "Two" } }
local THREE: { Dropdown.Item } =
	{ { value = "one", label = "One" }, { value = "two", label = "Two" }, { value = "three", label = "Three" } }
local LONG: { Dropdown.Item } = {}
for i = 1, 40 do
	table.insert(LONG, { value = `row-{i}`, label = `Row {i}`, disabled = i % 3 == 1 })
end

return ui.row {
	w_full = true,
	h_full = true,
	p = "$space.6",
	gap = "$space.6",
	items = "start",
	Dropdown {
		value = plain,
		label = "Plain",
		items = PLAIN,
		search = false,
		actions = {
			{
				label = "Do it",
				icon = "plus",
				on_click = function()
					acted:set(acted:peek() + 1)
				end,
			},
		},
	},
	Dropdown { value = searched, label = "Searched", items = LONG, search = "Search rows…" },
	Dropdown {
		value = beside,
		label = "Beside",
		items = TWO,
		search = false,
		extra = ds.Switch { value = switched, label = "Extra switch" },
	},
	-- As the model picker's: it opens folded on its choice, and a pick folds
	-- it again, the panel staying.
	Dropdown {
		value = folding,
		label = "Folding",
		items = THREE,
		search = "Search folding…",
		keep_open = true,
		expanded = function(): boolean
			return opened_out:get()
		end,
		on_expand = function()
			opened_out:set(true)
		end,
		on_open = function()
			opened_out:set(false)
		end,
		on_choose = function()
			opened_out:set(false)
		end,
		on_escape = function(): boolean
			if opened_out:peek() then
				opened_out:set(false)
				return true
			end
			return false
		end,
	},
}
