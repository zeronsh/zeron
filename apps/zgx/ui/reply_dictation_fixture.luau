local ds = require("@ds")
ds.setup()
local D = require("@app/screens/chat/dictation")
local prefs = require("@app/screens/settings/prefs")
prefs.dictation:set(true)
local draft = ui.state("dictation_notes", "")
local sent = ui.state("reply_sent", "")
local times = ui.state("reply_times", "")
local serial = 0
local function phase(name: string, more: any?)
	local s: any = { serial = serial, phase = name, target = "field-1" }
	for k, v in more or {} do
		s[k] = v
	end
	D.state:set(s)
end
ui.command { id = "begin", run = function()
	serial = 1
	D.begin(serial, "field-1")
	phase("listening")
end }
ui.command { id = "finalizing", run = function() phase("finalizing") end }
ui.command { id = "final", run = function() phase("final", { text = "你好 🌎" }) end }
ui.command { id = "empty", run = function() phase("final", { text = " " }) end }
ui.command { id = "fail", run = function() phase("failed", { error = "Unavailable" }) end }
return ui.column {
	w_full = true, h_full = true, p = "$space.4",
	ds.ReplyComposer {
		value = draft, name = "Reply", open = true,
		on_submit = function(text: string)
			sent:set(text)
			times:append("x")
		end,
	},
}
