local key = ui.persist("rebind_key", "cmd+j")
local ran = ui.state("rebind_ran", 0)

ui.command {
	id = "demo.toggle",
	title = "Toggle the thing",
	menu = "View",
	key = key:peek(),
	run = function()
		ran:add(1)
	end,
}

return ui.column {
	p = 24,
	gap = 12,
	ui.text { function() return `Bound to {key:get()} · ran {ran:get()} times` end },
	ui.button {
		"Bind to ⌘L",
		on_click = function()
			key:set("cmd+l")
		end,
	},
	ui.button {
		"Bind to ⌘J",
		on_click = function()
			key:set("cmd+j")
		end,
	},
}
