-- A submenu's hover intent: the pointer on its way from a row to the submenu
-- that row opened, crossing the rows between, keeps it open. One module for
-- every nested popup (ds/context_menu's, the composer's Where), so they all
-- forgive the same diagonal.
--
-- It knows geometry and time, and nothing of rows: a row is whatever the
-- caller passes (a place in a list, a record). The caller says where the
-- pointer is, and `over` answers whether to wait or hand over at once:
--
--   local intent = SafeTriangle.new {
--     panel = function() … the open submenu's panel end,
--     trigger = function() … the row that opened it end,
--     is_open = function() … whether one is open, untracked end,
--     commit = function(row) … the pointer rested on `row`: it takes over end,
--   }
--   on the open trigger:  intent.on_trigger(p)
--   on another row:       if not intent.over(row, p) then hand over end
--   off that row:         intent.left(row)
--   on the submenu:       intent.entered()
--   closed, or a key:     intent.reset()
--
-- (Zeron's hover intent: crates/ui/src/popover/hover_intent.rs.)

local Menu = require("@self/menu")

local M = {}

export type Point = { x: number, y: number }
-- What has a box in the window (an element, or a ref to one).
type Box = any
export type Options = {
	panel: () -> Box?,
	trigger: () -> Box?,
	is_open: () -> boolean,
	commit: (row: any) -> (),
	grace: number?,
	slack: number?,
	nudge: number?,
}
export type Intent = {
	-- The pointer is on the open submenu's trigger (`p`: where it moved to).
	on_trigger: (p: Point?) -> (),
	-- It is on another row: true, wait (it is heading for the submenu);
	-- false, that row takes over now.
	over: (row: any, p: Point?) -> boolean,
	left: (row: any) -> (),
	-- It reached the submenu: nothing is waiting any more.
	entered: () -> (),
	-- Whether a row is waiting on where the pointer goes.
	holding: () -> boolean,
	reset: () -> (),
}

-- How long the pointer may take crossing other rows before the one it rests
-- on takes over (renewed while it keeps moving toward the submenu), and how
-- far the pointer must move to count as heading somewhere.
local GRACE, NUDGE = 300, 2

-- Whether the pointer at `p`, having last rested on the trigger at `o`, is
-- still heading for the submenu `b` (on the left of it, `left`): the menus'
-- own corridor (`Menu.toward`), or with `slack`, the triangle from `o` to the
-- submenu's near edge, its ends `slack` past the submenu's top and foot.
function M.toward(o: Point, p: Point, b: Box, left: boolean, slack: number?): boolean
	if slack == nil then
		return Menu.toward(o, p, b, left)
	end
	local bx, by, bw, bh = b.x, b.y, b.width, b.height
	if not (bx and by and bw and bh) then
		return false
	end
	local room = slack :: number
	local edge = if left then bx + bw else bx
	local dir = if left then -1 else 1
	local distance = (edge - o.x) * dir
	local advance = (p.x - o.x) * dir
	if distance <= 0 or advance <= 0 or advance > distance + room then
		return false
	end
	local f = math.min(advance / distance, 1)
	local top = o.y + (by - room - o.y) * f
	local bottom = o.y + (by + bh + room - o.y) * f
	return p.y >= top and p.y <= bottom
end

-- Whether the submenu `panel` stands on the left of its `trigger`.
local function on_left(trigger: Box, panel: Box): boolean
	local px, tx = panel.x, trigger.x
	return px ~= nil and tx ~= nil and (px :: number) < (tx :: number)
end

-- The arrow pointing from `trigger` to its open submenu, the way it really
-- opened (right to left, or flipped short of room).
function M.into(trigger: Box, panel: Box): string
	return if on_left(trigger, panel) then "ArrowLeft" else "ArrowRight"
end

-- The arrow pointing from the submenu back to its `trigger`.
function M.back(trigger: Box, panel: Box): string
	return if on_left(trigger, panel) then "ArrowRight" else "ArrowLeft"
end

function M.new(options: Options): Intent
	local grace = options.grace or GRACE
	local slack = options.slack
	local nudge = options.nudge or NUDGE
	-- Where the pointer last was on the trigger; the row waiting, where the
	-- pointer was on it, and how to stop the wait; the row it is on now.
	local origin: Point? = nil
	local waiting: any = nil
	local waiting_at: Point? = nil
	local stop: (() -> ())? = nil
	local under: any = nil

	local function cancel()
		if stop then
			stop()
			stop = nil
		end
		waiting = nil
		waiting_at = nil
	end
	local function reset()
		cancel()
		origin = nil
	end
	-- `row` waits, the grace from now: still on it by then, it takes over.
	local function arm(row: any, p: Point?)
		cancel()
		waiting = row
		waiting_at = p
		stop = ui.after(grace, function()
			stop = nil
			local was = waiting
			waiting = nil
			waiting_at = nil
			if was ~= nil and under == was then
				options.commit(was)
			end
		end)
	end

	local self: Intent = {
		on_trigger = function(p: Point?)
			under = nil
			cancel()
			if p then
				origin = p
			end
		end,
		over = function(row: any, p: Point?): boolean
			under = row
			if not options.is_open() then
				reset()
				return false
			end
			local panel, trigger = options.panel(), options.trigger()
			if not panel or not trigger or trigger.x == nil or trigger.y == nil then
				reset()
				return false
			end
			local left = on_left(trigger, panel)
			-- Crossed the trigger too fast for a move on it: from its edge
			-- nearest the submenu, at its middle.
			local from = origin
			if not from then
				local tw, th = trigger.width or 0, trigger.height or 0
				from = { x = if left then trigger.x else trigger.x + tw, y = trigger.y + th / 2 }
				origin = from
			end
			-- Just entered: where it is heading is for its first move to say.
			if not p then
				if waiting ~= row then
					arm(row, nil)
				end
				return true
			end
			if not M.toward(from :: Point, p, panel, left, slack) then
				reset()
				return false
			end
			local dir = if left then -1 else 1
			local was = if waiting == row then waiting_at else nil
			local forward = if was then (p.x - was.x) * dir else nudge
			-- Turning back hands over; going on renews the wait.
			if waiting == row and forward <= -nudge then
				reset()
				return false
			end
			if waiting ~= row or forward >= nudge then
				arm(row, p)
			end
			return true
		end,
		left = function(row: any)
			if under == row then
				under = nil
			end
		end,
		entered = cancel,
		holding = function(): boolean
			return waiting ~= nil
		end,
		reset = reset,
	}
	return self
end

return M
