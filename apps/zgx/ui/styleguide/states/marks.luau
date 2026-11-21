-- Marks' states: every harness's and provider's mark on its tile at three
-- sizes, and bare (no tile, in the text's colour) at two.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

local NAMES = {
	"claude",
	"openai",
	"cursor",
	"grok",
	"devin",
	"opencode",
	"antigravity",
	"pi",
	"hermes",
	"muse",
	"provider-anthropic",
	"provider-openai",
	"provider-openrouter",
	"provider-gemini",
	"provider-xai",
	"provider-deepseek",
}

return function(): { Child }
	local rows: { any } = {}
	for _, name in NAMES do
		local n = name :: any
		table.insert(rows, {
			label = name,
			h = 68,
			cells = {
				ds.Mark { name = n, size = 28 },
				ds.Mark { name = n },
				ds.Mark { name = n, size = 56 },
				ui.div { color = "$text.primary", ds.Mark { name = n, size = 16, bare = true } },
				ui.div { color = "$text.primary", ds.Mark { name = n, size = 20, bare = true } },
			},
		})
	end
	return {
		specimen.Set {
			specimen.Matrix {
				columns = { "tile, 28", "tile, 40", "tile, 56", "bare, 16", "bare, 20" },
				rows = rows,
				cell_w = 120,
			},
		},
	}
end
