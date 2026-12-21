local ds = require("@ds")
ds.setup()
local D = require("@app/screens/chat/dictation")
local prefs = require("@app/screens/settings/prefs")
prefs.dictation:set(true)
local draft = ui.state("dictation_draft", "")
local notes = ui.state("dictation_notes", "")
local command = ui.state("dictation_command", "")
local kept = ui.state("dictation_notes_kept", true)
local serial = 0
local function said(text: string)
	D.state:set({ serial = D.state:peek().serial or serial, phase = "final", text = text })
end
ui.command { id = "begin", run = function()
	serial += 1
	D.begin(serial)
	D.state:set({ serial = serial, phase = "listening" })
end }
ui.command { id = "final", run = function() said("你好 🌎") end }
ui.command { id = "off", run = function() prefs.dictation:set(false) end }
ui.command { id = "on", run = function() prefs.dictation:set(true) end }
ui.command { id = "drop", run = function() kept:set(false) end }
return ui.column {
	w_full = true, h_full = true, justify = "end", gap = "$space.4", p = "$space.4",
	ui.show(kept, ui.div { id = "notes-box", ds.TextArea { value = notes, label = "Notes", w_full = true } }),
	ui.div { id = "command-box", ds.TextArea { value = command, label = "Command", mono = true, w_full = true } },
	ds.Composer {
		running = ui.state("dictation_running", false),
		model = ui.state("dictation_agent_model", nil :: string?),
		effort = ui.state("dictation_effort", nil :: string?), harnesses = {}, models = {},
		dictation = D.bind(draft, function() return "draft" end, function() return false end, "main"),
		value = draft, on_send = function() end,
	},
}
