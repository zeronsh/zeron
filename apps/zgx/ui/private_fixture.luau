ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
ds.PrivateText.hidden:set(false)

local EMAILS = { "mara@halcyon.dev", "theo.lindqvist@halcyon.dev", "ines_duarte+zeron@north-wind.io" }

local stand_ins = ui.state("private_stand_ins", {} :: { string })
local list = {}
for _, e in EMAILS do
	table.insert(list, ds.PrivateText.stand_in(e))
end
stand_ins:set(list)

ui.command {
	id = "private.hide",
	title = "Hide addresses",
	run = function()
		ds.PrivateText.hidden:set(true)
	end,
}
ui.command {
	id = "private.show",
	title = "Show addresses",
	run = function()
		ds.PrivateText.hidden:set(false)
	end,
}

local rows: { Node } = {}
for i, e in EMAILS do
	table.insert(rows, ds.Settings.Row { label = `Person {i}`, description = e, private_description = true })
end

return ui.column {
	id = "private",
	p = "$space.6",
	gap = "$space.4",
	w_full = true,
	h_full = true,
	ds.Settings.Group(rows :: any),
	ui.row {
		id = "private-line",
		gap = "$space.1",
		items = "baseline",
		ui.text { "Signed in as", text_size = "$font.size.md" },
		ds.PrivateText { "mara@halcyon.dev", text_size = "$font.size.md" },
	},
	-- In a row pressed as a whole (a menu's): no reveal of its own.
	ui.row {
		id = "private-pressed",
		gap = "$space.1",
		ui.text { "Account", text_size = "$font.size.md" },
		ds.PrivateText { "theo.lindqvist@halcyon.dev", reveal = false, text_size = "$font.size.md" },
	},
}
