--!strict

local Badge = require("@ds/badge")
local Text = require("@ds/text") :: any
local control = require("@ds/control")

local GLYPH: { [string]: string } = {
	open = "pull-request",
	merged = "git-merge",
	closed = "pull-request-closed",
	draft = "pull-request-draft",
}
-- The card's own rows' glyph (ds/session_card).
local GLYPH_SIZE = control.ICON.xs

return function(pr: () -> any): Node
	local function state(): string
		local now = pr()
		local s = if now then now.state else nil
		return if s and GLYPH[s] then s else "open"
	end
	return ui.row {
		class = "github-pr-card-row",
		w_full = true,
		gap = "$space.2",
		items = "center",
		ui.div { w = GLYPH_SIZE, h = GLYPH_SIZE, shrink = 0 },
		Text {
			function(): string
				local now = pr()
				return if now then now.title or "" else ""
			end,
			style = "footnote",
			tone = "secondary",
			grow = 1,
			min_w = 0,
			truncate = true,
		},
		ui.presence(function(): string
			local now = pr()
			return `{state()}:{if now then now.number else ""}`
		end, function(): Node
			local now = pr()
			return Badge.PullRequest { state = state() :: any, number = if now then now.number else nil, size = "sm" }
		end),
	}
end
