local node = require("./shell_fixture")
local toast = require("@ds/toast")

local shown: { number } = {}
local count = ui.state("host_toasts_fixture_count", 0)
ui.command {
	id = "fixture.toast",
	title = "Fixture: one of the app's toasts",
	menu = "Fixture",
	run = function()
		count:set(count:peek() + 1)
		table.insert(shown, toast.show { title = `Pushed to origin ({count:peek()})`, body = "main is up to date.", tone = "success", duration = 0 })
	end,
}
ui.command {
	id = "fixture.toasts_clear",
	title = "Fixture: put the app's toasts away",
	menu = "Fixture",
	run = function()
		for _, id in shown do
			toast.dismiss(id)
		end
		shown = {}
	end,
}

return node
