ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local Update = require("@app/screens/engine/update")
local sessions = require("@account/sessions") :: any

local restarts = ui.state("test_engine_restarts", 0)
Update.call_restart = function(): any
	restarts:set(restarts:peek() + 1)
	return { after = function() end }
end

local chats = ui.state("test_engine_chats", {} :: { any })
ui.effect(function()
	sessions.now:set({ state = "ready", chats = chats:get(), archived = {}, devices = {}, projects = {} })
end)

return ui.column {
	w = 240,
	p = "$space.2",
	Update.Watch(),
	Update.Notice(),
}
