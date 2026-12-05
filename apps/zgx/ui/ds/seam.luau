local motion = require("@self/motion")

local M = {}

M.REACH = 10

export type Drag = {
	nudge: State<number>,
	pinned: State<boolean>,
	at: (want: number, least: number, most: number) -> (),
	release: () -> (),
}

function M.drag(): Drag
	local nudge = ui.use_state(0)
	local pinned = ui.use_state(false)
	local edge = 0
	local bouncing: any = nil
	local function stop()
		if bouncing then
			bouncing:cancel()
			bouncing = nil
		end
		if nudge:peek() ~= 0 then
			nudge:set(0)
		end
	end
	local function at(want: number, least: number, most: number)
		local now = if want < least - 0.5 then -1 elseif want > most + 0.5 then 1 else 0
		if now == edge then
			return
		end
		edge = now
		pinned:set(now ~= 0)
		stop()
		local params = if now ~= 0 then motion.bounce(now) else nil
		if params then
			bouncing = anime.animate(nudge, params)
		end
	end
	local function release()
		edge = 0
		if pinned:peek() then
			pinned:set(false)
		end
	end
	return { nudge = nudge, pinned = pinned, at = at, release = release }
end

function M.lit(on: () -> boolean, drag: Drag): any
	return motion.tween(
		ui.computed(function(): number
			return if on() and not drag.pinned:get() then 1 else 0
		end),
		motion.hover()
	)
end

return M
