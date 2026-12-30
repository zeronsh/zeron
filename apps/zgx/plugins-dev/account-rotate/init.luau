local zeron = require("./zeron")("account-rotate")

local service = zeron.service()

service:on("rotating", function(e)
	if e.status == "waiting" then
		zeron.toast(`Claude Code is at {e.remaining}% ({e.window}). Switching to {e.to} when its chats finish.`)
	end
end)

service:on("rotated", function(e)
	zeron.toast(`Claude Code switched to {e.to}.`)
end)

service:on("stuck", function(e)
	zeron.toast(`Claude Code is at {e.remaining}% ({e.window}), and no other saved account has more left.`)
end)
