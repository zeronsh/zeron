--!nonstrict
-- Lane 04: script time of the camera work added per frame (pixel grid lines
-- and path, a momentum step, the wheel policy, a preference read), median and
-- p99 over many runs, with generous budgets so a regression shows. Run from
-- the repo root:  luau -O2 design-lab/tests/cam_bench.luau
local CamMath = require("../overlay/tab/cam_math")
local Glide = require("../overlay/tab/cam_glide")
local Prefs = require("../overlay/tab/cam_prefs")

local function stats(f, n)
	local t = {}
	for i = 1, n do
		local t0 = os.clock()
		f(i)
		t[i] = (os.clock() - t0) * 1000
	end
	table.sort(t)
	return t[math.floor(n / 2)], t[math.floor(n * 0.99)]
end

-- a path builder shaped like ui.path(): chained move/line calls
local function path()
	local p = { n = 0 }
	function p:move(_x, _y) self.n += 1 return self end
	function p:line(_x, _y) self.n += 1 return self end
	return p
end
local function grid(v, w, h)
	local xs, ys = CamMath.grid_lines(v, w, h)
	local p = path()
	for _, x in xs do
		p = p:move(x, 0):line(x, h)
	end
	for _, y in ys do
		p = p:move(0, y):line(w, y)
	end
	return p.n
end

-- as drawn now: cut to the top-level layers' bounds (runtime fix), boxes
-- from a dense board (n screens in a grid, 1440 x 900 each, 80 apart)
local function screens(n)
	local out = {}
	for i = 0, n - 1 do
		table.insert(out, { (i % 20) * 1520, math.floor(i / 20) * 980, 1440, 900 })
	end
	return out
end
local function grid_cut(v, w, h, boxes)
	local seg = CamMath.grid_segments(v, w, h, boxes)
	local p = path()
	for i = 1, #seg, 4 do
		p = p:move(seg[i], seg[i + 1]):line(seg[i + 2], seg[i + 3])
	end
	return p.n
end

local rows = {}
local function row(name, med, p99, budget, on_median)
	table.insert(rows, string.format("%-44s median %.4f ms  p99 %.4f ms  (budget %.1f%s)", name, med, p99, budget,
		if on_median then " median" else ""))
	assert((if on_median then med else p99) < budget, name .. " over budget")
end

local m, p = stats(function(i) grid({ x = i * 0.37, y = -i * 0.21, zoom = 4.01 }, 3840, 2160) end, 2000)
row("pixel grid 4K at 401 % (worst: ~1500 lines)", m, p, 4)
m, p = stats(function(i) grid({ x = i * 0.37, y = -i * 0.21, zoom = 8 }, 1920, 1080) end, 2000)
row("pixel grid 1080p at 800 %", m, p, 2)
m, p = stats(function(i) grid({ x = i, y = i, zoom = 2 }, 1920, 1080) end, 5000)
row("pixel grid hidden (200 %)", m, p, 0.5)
local dense = screens(400)
m, p = stats(function(i) grid_cut({ x = -1500 * 4.01 + i * 0.37, y = -800 * 4.01, zoom = 4.01 }, 3840, 2160, dense) end, 2000)
row("grid cut to 400 screens, 4K at 401 %", m, p, 6)
m, p = stats(function(i) grid_cut({ x = -1500 * 8 + i * 0.37, y = -880 * 8, zoom = 8 }, 1920, 1080, dense) end, 2000)
row("grid cut to 400 screens, 1080p at 800 %", m, p, 3)

do
	local t = 0
	local frames = {}
	local ui = { now = function() return t end, next_frame = function(f) table.insert(frames, f) return true end }
	local v = { x = 0, y = 0, zoom = 1 }
	local g = Glide.new(ui, { peek = function() return v end }, function(x, y, z) v = { x = x, y = y, zoom = z } end, function() return true end)
	m, p = stats(function()
		if #frames == 0 then
			g.begin()
			for _ = 1, 32 do
				t += 8
				g.sample(30, 10)
			end
			g.release(t)
		end
		local f = table.remove(frames)
		t += 8.33
		if f then
			f()
		end
	end, 20000)
	row("momentum step", m, p, 0.2)
	m, p = stats(function()
		g.begin()
		for _ = 1, 32 do
			t += 8
			g.sample(30, 10)
		end
		g.release(t)
		g.cancel()
	end, 5000)
	row("32 samples + release (velocity fit)", m, p, 0.5)
end

-- A Canvas resize on a large document: the roots' boxes gathered as the
-- canvas's root_boxes() does (index walk + copy into a list), then
-- CamMath.resized (one pass; reach over what showed). Runs once per
-- size change, never during a pan or zoom. Near-worst cases: the objects
-- that show are at the end of the list, or none shows (every box walked).
do
	local function index(n)
		local by, kids = {}, {}
		for i, b in screens(n) do
			local id = "n" .. i
			by[id] = { bounds = b }
			kids[i] = id
		end
		return { by = by, kids = { [""] = kids } }
	end
	local function root_boxes(ix)
		local out = {}
		for _, id in ix.kids[""] do
			local nd = ix.by[id]
			if nd and nd.bounds then
				table.insert(out, nd.bounds)
			end
		end
		return out
	end
	local ins = { l = 290, t = 60, r = 0, b = 0 }
	for _, n in { 1000, 5000, 20000 } do
		local ix = index(n)
		local last = screens(n)[n]
		-- the view shows only the last screen's left edge; the Canvas narrows
		-- so it must shift (every box measured in showing and in reach)
		local v = { x = 290 + 1200 - last[1] * 0.5, y = 60 - last[2] * 0.5, zoom = 0.5 }
		-- (gated on the median: each run gathers n boxes afresh, so its tail is
		-- the collector and the host's load, not the walk)
		local budget = n / 1000 * 0.3 + 0.3
		m, p = stats(function(i)
			local w = 1200 - (i % 2) * 400
			CamMath.resized(v, { w = 1600, h = 900 }, { w = w, h = 900 }, root_boxes(ix), ins)
		end, if n > 5000 then 200 else 1000)
		row(string.format("resize, %d roots (shown at the end)", n), m, p, budget, true)
		-- nothing showed: one pass, view kept
		local away = { x = -1e7, y = 0, zoom = 0.5 }
		m, p = stats(function()
			CamMath.resized(away, { w = 1600, h = 900 }, { w = 800, h = 900 }, root_boxes(ix), ins)
		end, if n > 5000 then 200 else 1000)
		row(string.format("resize, %d roots, panned away", n), m, p, budget, true)
	end
end

local P = { wheel_zoom = true, invert_zoom = true }
m, p = stats(function(i) CamMath.wheel_action({ dx = 0, dy = i % 7 - 3, meta = i % 2 == 0 }, P) end, 20000)
row("wheel policy", m, p, 0.1)
m, p = stats(function() Prefs.peek("snap_pixels") end, 20000)
row("preference read", m, p, 0.1)

for _, r in rows do
	print(r)
end
print("cam_bench ok")
