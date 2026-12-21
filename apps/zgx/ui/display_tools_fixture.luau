ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local T = require("@ds/transcript")

local messages = ui.shared("transcript_messages", {} :: { any })

return ui.component(function(): Node
	return ui.column {
		id = "conversation",
		w_full = true,
		h_full = true,
		T.Transcript { messages = messages },
	}
end)({})
