-- Statuses' states: every state an agent can be in, as a chat's header
-- shows it (glyph and name), a list's tag, its dot and its glyph alone.
local ds = require("@ds")
local specimen = require("@styleguide/doc/specimen")

local KINDS: { ds.StatusKind } =
	{ "working", "connecting", "waiting", "input", "approval", "plan", "done", "failed", "limited", "woke" }

return function(): { Child }
	-- Working for 47 seconds when the page opened.
	local started = os.time() - 47
	local rows: { any } = {}
	for _, kind in KINDS do
		table.insert(rows, {
			label = kind,
			h = 36,
			cells = {
				ds.Status { kind = kind, since = if kind == "working" then started else nil },
				ds.StatusTag { kind = kind },
				ds.StatusDot { kind = kind },
				ds.StatusIcon { kind = kind },
				ds.StatusIcon { kind = kind, size = 20 },
			},
		})
	end
	return {
		specimen.Set {
			specimen.Matrix {
				columns = { "header", "tag", "dot", "glyph", "glyph, 20" },
				rows = rows,
				cell_w = 200,
			},
		},
	}
end
