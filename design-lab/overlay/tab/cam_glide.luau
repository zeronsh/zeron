-- Momentum after a pan drag (hand tool, Space or the middle button), as
-- the format's camera: the last 32 pointer samples, a least-squares velocity over
-- the newest 60 ms, then an exponential glide that covers velocity x tau and
-- stops below 15 points a second. A release more than 40 ms after the last
-- move (the pointer held still) throws nothing, slow releases (under 400
-- points a second) neither, and fast ones are capped at 6000.
--
-- Frames come from the window clock (ui.next_frame) where the host has it,
-- else a 120 Hz timer; each step uses the real elapsed time, so a missed
-- frame moves further instead of slowing the glide. Any new press, wheel,
-- pinch, zoom command or view change stops it (cancel()).
local M = {}

M.CAP = 32
M.WINDOW_MS = 60
M.MOUSE = { tau = 0.3, min = 400, max = 6000, idle = 40 }
M.TOUCH = { tau = 0.45, min = 200, max = 10000, idle = 50 }
M.END_SPEED = 15 -- points per second
M.PERIOD = 1000 / 120
M.MAX_DT = 0.25 -- seconds: a long stall finishes no more than this much at once

-- Least-squares slope of value over time (seconds) for the samples within
-- WINDOW_MS of `t_end` (at least two), newest first, as the format's gestureVelocity.
function M.velocity(times: { number }, vals: { number }, count: number, head: number, t_end: number): number
	local n, sx, sy, sxx, sxy = 0, 0, 0, 0, 0
	for s = 1, count do
		local c = (head - s) % M.CAP + 1
		local age = t_end - times[c]
		if age >= 0 then
			if n >= 2 and age > M.WINDOW_MS then
				break
			end
			local u = -age / 1000
			local d = vals[c]
			n += 1
			sx += u
			sy += d
			sxx += u * u
			sxy += u * d
		end
	end
	if n < 2 then
		return 0
	end
	local den = n * sxx - sx * sx
	if den < 1e-9 then
		return 0
	end
	return (n * sxy - sx * sy) / den
end

-- new(ui, view, present, enabled): `present(x, y, zoom)` shows a view
-- without cancelling anything; `enabled()` says whether momentum may run now
-- (the preference and reduced motion).
function M.new(ui: any, view: any, present: (number, number, number) -> (), enabled: () -> boolean): any
	local G = {}
	local times, px, py = table.create(M.CAP, 0), table.create(M.CAP, 0), table.create(M.CAP, 0)
	local head, count = 0, 0 -- (head: the next slot, 0-based)
	local sum_x, sum_y = 0, 0
	local glide: any = nil
	local gen = 0
	local last_t: number? = nil

	local function now(): number
		return ui.now()
	end

	function G.begin()
		G.cancel()
		head, count, sum_x, sum_y = 0, 0, 0, 0
	end

	-- A pan step of (dx, dy) screen points at time t (ms, default now).
	function G.sample(dx: number, dy: number, t: number?)
		sum_x += dx
		sum_y += dy
		local i = head + 1
		times[i], px[i], py[i] = t or now(), sum_x, sum_y
		head = (head + 1) % M.CAP
		count = math.min(count + 1, M.CAP)
	end

	function G.active(): boolean
		return glide ~= nil
	end

	function G.cancel(): boolean
		local was = glide ~= nil
		glide = nil
		gen += 1
		return was
	end

	local tick: (frame: any?, interval: any?) -> ()
	local function schedule()
		local mine = gen
		local function run(...)
			if mine == gen then
				tick(...)
			end
		end
		if ui.next_frame and ui.next_frame(run) then
			return
		end
		ui.after(M.PERIOD, run)
	end

	function tick(_frame: any?, _interval: any?)
		local g = glide
		if not g then
			return
		end
		local t = now()
		local dt = math.clamp((t - (last_t or (t - M.PERIOD))) / 1000, 0, M.MAX_DT)
		last_t = t
		local v = view:peek()
		if not v then
			glide = nil
			return
		end
		local keep = math.exp(-dt / g.tau)
		local mx, my = g.rx * (1 - keep), g.ry * (1 - keep)
		g.rx *= keep
		g.ry *= keep
		if mx ~= 0 or my ~= 0 then
			present(v.x + mx, v.y + my, v.zoom)
		end
		if math.sqrt(g.rx * g.rx + g.ry * g.ry) / g.tau < M.END_SPEED then
			glide = nil
			return
		end
		schedule()
	end

	-- The pointer let go at time t (ms, default now). Returns true when a
	-- glide started. `kind` "touch" uses the format's touch constants.
	function G.release(t: number?, kind: string?): boolean
		local c = if kind == "touch" then M.TOUCH else M.MOUSE
		local at = t or now()
		local n = count
		count = 0
		if not enabled() or n < 2 then
			return false
		end
		local last = times[(head - 1) % M.CAP + 1]
		if at - last > c.idle then
			return false
		end
		local vx = M.velocity(times, px, n, head, last)
		local vy = M.velocity(times, py, n, head, last)
		local speed = math.sqrt(vx * vx + vy * vy)
		if speed < c.min then
			return false
		end
		if speed > c.max then
			vx, vy = vx * c.max / speed, vy * c.max / speed
		end
		G.cancel()
		glide = { rx = vx * c.tau, ry = vy * c.tau, tau = c.tau }
		last_t = at
		schedule()
		return true
	end

	-- (tests) what is left to travel
	function G.remaining(): (number, number)
		if not glide then
			return 0, 0
		end
		return glide.rx, glide.ry
	end

	return G
end

return M
