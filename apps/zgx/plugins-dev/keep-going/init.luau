local zeron = require("./zeron")("keep-going")

zeron.service():on("continued", function(e)
	local title = e.chat
	local session = zeron.sessions()[e.chat]
	if session and session.title then
		title = session.title
	end
	zeron.toast(`Sent "continue" to {title}.`)
end)
