local ds = require("@ds")
ds.setup()
local D = require("@app/screens/chat/dictation")
local prefs = require("@app/screens/settings/prefs")
prefs.dictation:set(true)
local draft = ui.state("dictation_draft", "")
local first = ui.state("dictation_first", "")
local second = ui.state("dictation_second", "")
local first_open = ui.state("dictation_first_open", false)
local second_open = ui.state("dictation_second_open", false)
local dictation = D.bind(draft, function() return "draft" end, function() return false end, "main")
local serial = 0
ui.command { id = "open", run = function() first_open:set(true); second_open:set(true) end }
ui.command { id = "begin", run = function()
	serial += 1
	D.begin(serial)
	D.state:set({ serial = serial, phase = "listening" })
end }
ui.command { id = "final", run = function() D.state:set({ serial = serial, phase = "final", text = "你好 🌎" }) end }
return ui.column {
	w_full = true, h_full = true, justify = "end", gap = "$space.4", p = "$space.4",
	ui.show(first_open, function() return ds.TextArea { value = first, name = "First", w_full = true } end),
	ui.show(second_open, function() return ds.TextArea { value = second, name = "Second", w_full = true } end),
	ds.Button { "Close first", on_click = function() first_open:set(false) end },
	ds.Composer {
		running = ui.state("dictation_running", false),
		model = ui.state("dictation_agent_model", nil :: string?),
		effort = ui.state("dictation_effort", nil :: string?), harnesses = {}, models = {},
		dictation = dictation, value = draft, on_send = function() end,
	},
}
