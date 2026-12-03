local zeron = require("./zeron")("account-pin")

local service = zeron.service()

service:on("pinned", function(e)
	zeron.toast(`A new Claude Code chat is running on {e.to}.`)
end)

service:on("lost", function(e)
	zeron.toast(`A saved account was removed; its chats run on the active account now.`)
end)
