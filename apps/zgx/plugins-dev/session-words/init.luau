local zeron = require("./zeron")("session-words")

local KEYS: { [string]: string } = {
	working = "status.working",
	input = "status.input",
	approval = "status.approval",
	failed = "status.failed",
	done = "status.done",
}

zeron.place {
	at = "#page-title",
	after = function(): Node
		local id = zeron.need("session").id
		return ui.text {
			id = "session-words",
			function(): string
				local key = KEYS[zeron.context_of("session", id).status or ""]
				return if key then zeron.s(key) else ""
			end,
			text_size = "$font.size.sm",
			color = "$text.secondary",
		}
	end,
}
