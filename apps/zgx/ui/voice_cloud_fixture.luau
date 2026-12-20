local ds = require("@ds")
ds.setup()
local prefs = require("@app/screens/settings/prefs")
local voice_cloud = require("@app/screens/settings/voice_cloud")

prefs.dictation_provider:set("gemini")
prefs.dictation_keys:set({ gemini = "AIza-test" })
prefs.dictation_cloud_models:set({ gemini = "gemini-2.5-flash", custom = "whisper-1" })
prefs.dictation_base_urls:set({ gemini = "https://generativelanguage.googleapis.com/v1beta", custom = "http://localhost:9000/v1" })

local out = ui.state("voice_cloud_fixture_out", {} :: any)
out:set({
	gemini = voice_cloud.payload("gemini"),
	custom = voice_cloud.payload("custom"),
})

return ui.text { "voice cloud fixture" }
