-- Progress through a flow: a dot per step, the current one drawn out long.
-- `Steps { count = 4, current = state }` (current counts from 1). Moving on,
-- the new step springs out as the last one draws in, and each dot eases to
-- its colour as it is reached or left. `count` may be a function (a flow
-- that grows or shortens as it goes): the dots there stay, a dot coming
-- fades in at its place and one going fades out, the rest sliding to
-- theirs.

local motion = require("@self/motion")
local locale = require("@self/locale")

export type Props = { count: number | () -> number, current: State<number> | () -> number }


return function(props: Props): Node
	local current = props.current
	local function at(): number
		return if type(current) == "function" then current() else current:get()
	end
	local DOT, LONG = ui.theme.get("zeron.steps.dot") :: number, ui.theme.get("zeron.steps.long") :: number
	local function dot(i: number): Node
		local here = ui.computed(function(): number
			return if at() == i then 1 else 0
		end)
		local reached = ui.computed(function(): number
			return if at() >= i then 1 else 0
		end)
		return ui.div {
			h = DOT,
			rounded = "$radius.full",
			-- (motion's: with motion reduced, a dot lands at once.)
			w = motion.spring(here, motion.sprung({ from = DOT, to = LONG }, "control")),
			bg = motion.tween(reached, motion.timed({ from = "$border.strong", to = "$text.primary" }, "slow")),
		}
	end
	local count = props.count
	-- Where the flow is, for assistive technology: "Step 2 of 4".
	local function said(): string
		local n = if type(count) == "function" then count() else count
		return locale.s("ds.steps.label", { current = tostring(at()), count = tostring(n) })
	end
	if type(count) == "number" then
		local dots: { Node } = {}
		for i = 1, count do
			table.insert(dots, dot(i))
		end
		return ui.row { role = "group", label = said, gap = "$space.1", items = "center", table.unpack(dots) }
	end
	local places = ui.computed(function(): { number }
		local out: { number } = {}
		for i = 1, count() do
			table.insert(out, i)
		end
		return out
	end)
	return ui.row {
		role = "group",
		label = said,
		items = "center",
		ui.each(places, dot, {
			key = function(i: number): number
				return i
			end,
			direction = "row",
			gap = "$space.1",
			items = "center",
			animate = motion.step("slow", "enter"),
			enter = motion.timed({ opacity = { 0, 1 } }, "base"),
			exit = motion.timed({ opacity = 0 }, "instant"),
		}),
	}
end
