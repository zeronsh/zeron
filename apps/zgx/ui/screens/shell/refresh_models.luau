local locale = require("@ds/locale")
local toast = require("@ds/toast")
local host = require("@app/screens/settings/host")

return function()
	host.call("chat.refresh_models", { force = true }):after(function()
		toast.show { title = locale.s("shell.palette.models_refreshed") }
	end, function()
		toast.show { title = locale.s("shell.palette.models_not_refreshed"), tone = "danger" }
	end)
end
