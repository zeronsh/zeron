-- A skeleton: where something is still on its way, its shape held in a
-- quiet wash that breathes, so a page keeps its layout as it loads and
-- nothing jumps when the real thing arrives.
--
-- `Skeleton { w = 120 }` a line of text; `h`, `rounded` for anything else;
-- `Skeleton.Row {}` a list row's shape, its lead and two lines.

local motion = require("@self/motion")
local control = require("@self/control")

local M = {}

export type Props = { w: any?, h: number?, w_full: boolean?, grow: number?, rounded: string? }

-- A second line's bar, under a title's.
M.LINE = 8

function M.Bar(props: Props): Node
	return ui.div {
		w = props.w,
		w_full = props.w_full,
		grow = props.grow,
		h = props.h or 10,
		shrink = 0,
		rounded = props.rounded or "$radius.sm",
		bg = "$zeron.secondary.hover",
		aria_hidden = true,
		-- (Still, with motion reduced.)
		opacity = if motion.reduced_now()
			then 0.8
			else ui.loop { from = 0.55, to = 1, duration = motion.AMBIENT.shimmer, yoyo = true, ease = "inOut(2)", fps = 30 },
	}
end

function M.Row(props: { lead: number?, title: number?, line: number?, trail: number? }): Node
	local lead = props.lead or 32
	return ui.row {
		w_full = true,
		px = "$space.4",
		py = "$space.3",
		gap = "$space.3",
		items = "center",
		M.Bar { w = lead, h = lead, rounded = "$radius.md" },
		ui.column {
			grow = 1,
			min_w = 0,
			gap = "$zeron.space.hair",
			ui.div { h = "$font.line.md", justify = "center", M.Bar { w = props.title or 140 } },
			if props.line ~= 0 then ui.div { h = "$font.line.sm", justify = "center", M.Bar { w = props.line or 240, h = M.LINE } } else nil,
		},
		if props.trail then M.Bar { w = props.trail, h = control.SCALE.xs, rounded = "$radius.lg" } else nil,
	}
end

return M
