local zeron = require("./zeron")("session-status")

local WORDS: { [string]: string } = {
	working = "Working",
	input = "Waiting for you",
	approval = "Needs your approval",
	failed = "Stopped",
	done = "Done",
}

zeron.place {
	at = "#page-title",
	after = function(): Node
		local id = zeron.need("session").id
		return ui.text {
			id = "session-status",
			function(): string
				return WORDS[zeron.context_of("session", id).status or ""] or ""
			end,
			text_size = "$font.size.sm",
			color = "$text.secondary",
			tabular = true,
		}
	end,
}
