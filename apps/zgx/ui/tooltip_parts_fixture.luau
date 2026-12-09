-- ds/tooltip's two shapes laid out flat (no hover): one text, and
-- several pieces (`parts`), each with braces a template would read.
local Tooltip = require("@ds/tooltip")

return ui.column {
	ui.div { id = "tip-one", Tooltip { "one {main}" } },
	ui.div {
		id = "tip-parts",
		Tooltip {
			"said",
			parts = function(): { string }
				return { "branch {main}", "2 {files}" }
			end,
		},
	},
}
