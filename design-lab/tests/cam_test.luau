--!nonstrict
-- Lane 04 camera: cam_math, cam_glide, cam_prefs, cam.attach on a fake ui
-- (zoom tool, wheel preferences, eased commands, momentum, pixel grid,
-- camera API) and the palette / menu / inspector extension. Run from the
-- repo root:
--   luau design-lab/tests/cam_test.luau -a "$(cat design-lab/overlay/tab/cam.luau)" "$(cat design-lab/overlay/tab/ext/p04_camera.luau)"
local cam_src, ext_src = ...
assert(type(cam_src) == "string" and type(ext_src) == "string", "pass cam.luau and ext/p04_camera.luau after -a")

local CamMath = require("../overlay/tab/cam_math")
local Glide = require("../overlay/tab/cam_glide")
local Prefs = require("../overlay/tab/cam_prefs")

local checks = 0
local function ok(cond, what)
	checks += 1
	if not cond then
		error("FAILED: " .. what, 2)
	end
end
local function near(a, b, eps)
	return math.abs(a - b) <= (eps or 1e-9) * math.max(1, math.abs(b))
end

-- cam_math -------------------------------------------------------------------
ok(CamMath.step(1, 1) == 1.5 and CamMath.step(1, -1) == 0.75, "steps around 100 %")
ok(CamMath.step(25, 1) == 25 and CamMath.step(0.02, -1) == 0.02, "steps stop at the ends")
ok(CamMath.step(0.9, 1) == 1 and CamMath.step(1.2, -1) == 1, "a level between steps goes to the neighbour")

do -- anchored zoom keeps the Canvas point under the anchor
	local v = { x = 37, y = -12, zoom = 0.8 }
	local x, y, z = CamMath.anchored(v, 2, 300, 200)
	local wx, wy = (300 - v.x) / v.zoom, (200 - v.y) / v.zoom
	ok(near(x + wx * z, 300) and near(y + wy * z, 200) and z == 2, "anchored zoom")
end

do -- fixed point: zooming about it by the ratio lands on the target view
	local a = { x = 120, y = 40, zoom = 0.5 }
	local b = { x = -900, y = -300, zoom = 3 }
	local px, py = CamMath.fixed_point(a, b)
	local r = b.zoom / a.zoom
	ok(near(px + (a.x - px) * r, b.x, 1e-9) and near(py + (a.y - py) * r, b.y, 1e-9), "fixed point carries any zoom move")
	ok(CamMath.fixed_point(a, { x = 1, y = 2, zoom = 0.5 }) == nil, "a pure pan has no fixed point")
end

do -- zoom to region fills the panel, centred
	local x, y, z = CamMath.region({ 100, 50, 200, 100 }, 800, 600, 0.02, 25, 1)
	ok(z == 4, "region zoom: the tighter axis")
	ok(near(x + 200 * z, 400) and near(y + 100 * z, 300), "region centred")
	local _, _, z2 = CamMath.region({ 0, 0, 1, 1 }, 800, 600, 0.02, 25, 1)
	ok(z2 == 25, "region clamps to the max zoom")
	local _, _, z3 = CamMath.region({ 0, 0, 0, 10 }, 800, 600, 0.02, 25, 1.7)
	ok(z3 == 1.7, "a degenerate region keeps the zoom")
	-- runtime: a region drawn beside the floating layers panel landed half
	-- under it; the area the panels leave is what it fills now
	local xi, yi, zi = CamMath.region({ 100, 50, 200, 100 }, 800, 600, 0.02, 25, 1, { l = 200, t = 0, r = 0, b = 0 })
	ok(zi == 3, "inset region zoom fits the uncovered width")
	ok(near(xi + 200 * zi, 200 + 300) and near(yi + 100 * zi, 300), "inset region centred in the uncovered area")
	local _, _, zc = CamMath.region({ 0, 0, 100, 100 }, 800, 600, 0.02, 25, 1, { l = 790, t = 0, r = 0, b = 0 })
	ok(zc == 6, "panels over nearly everything: the whole panel")
end

do -- resize and first sight (lane 17: the board left the screen after a
	-- Properties toggle or a document change on the 01+17 build)
	local frame = { 0, 0, 1120, 630 }
	-- the whole-board fit in a 645 x 1120 editor, as the screenshot showed it
	local z = (645 - 2 * math.floor(645 * 0.12)) / 1120
	local v = { x = 645 / 2 - 560 * z, y = 1120 / 2 - 315 * z, zoom = z }
	local before, grown = { w = 645, h = 1120 }, { w = 645, h = 3000 }
	-- re-centring (the baseline) carried it below the clipped bottom
	local oy = v.y + (grown.h - before.h) / 2
	ok(oy > 1120, "re-centring on growth put the board past the visible edge")
	local nx, ny = CamMath.resized(v, before, grown, frame)
	ok(nx == v.x and ny == v.y, "growth keeps the board where it is")
	nx, ny = CamMath.resized(v, grown, before, frame)
	ok(nx == v.x and ny == v.y, "shrinking back keeps it too (toggle twice: same place)")
	ok(CamMath.meets(frame, { x = nx, y = ny, zoom = z }, before), "and it stays in sight")
	-- content that would leave the canvas entirely moves back as little as
	-- shows a strip of it (02: minimise the shift)
	local right = { x = 600, y = 0, zoom = 1 }
	local cx, cy = CamMath.resized(right, { w = 1000, h = 600 }, { w = 300, h = 600 }, { 0, 0, 300, 300 })
	ok(cx == 300 - CamMath.KEEP_STRIP and cy == 0, `content pushed out entirely: a strip back, no more ({cx})`)
	ok(CamMath.meets({ 0, 0, 300, 300 }, { x = cx, y = cy, zoom = 1 }, { w = 300, h = 600 }), "so it is still in sight")
	-- content already out of view (panned away) is left alone
	local away = { x = 5000, y = 0, zoom = 1 }
	local ax, ay = CamMath.resized(away, { w = 1000, h = 600 }, { w = 800, h = 600 }, { 0, 0, 100, 100 })
	ok(ax == 5000 and ay == 0, "a panned-away view is not pulled back")
	ax = CamMath.resized(right, { w = 1000, h = 600 }, { w = 300, h = 600 }, nil)
	ok(ax == 600, "no content: the view stays")

	-- extreme shrink: keeping the centre alone is not enough
	local function shown(r, x, y, zoom, s) -- visible screen extent per axis
		local x0, y0 = r[1] * zoom + x, r[2] * zoom + y
		local x1, y1 = x0 + r[3] * zoom, y0 + r[4] * zoom
		return math.min(x1, s.w) - math.max(x0, 0), math.min(y1, s.h) - math.max(y0, 0)
	end
	local strip = CamMath.KEEP_STRIP
	local o1 = { x = 0, y = 0, zoom = 1 }
	local far = { 1100, 100, 50, 50 }
	ok(not CamMath.meets(far, { x = -450, y = 0, zoom = 1 }, { w = 300, h = 600 }), "centre kept alone: x 650..700, still outside 300")
	local sx, sy = CamMath.resized(o1, { w = 1200, h = 600 }, { w = 300, h = 600 }, far)
	local wx, wy = shown(far, sx, sy, 1, { w = 300, h = 600 })
	ok(CamMath.meets(far, { x = sx, y = sy, zoom = 1 }, { w = 300, h = 600 }), "sharp shrink (x): still reachable")
	ok(near(wx, strip) and near(wy, 50), `a {strip}-point strip shows at the right edge ({wx} x {wy})`)
	ok(sy == 0, "the axis that kept it untouched (no centre move: same height)")
	-- the same on y
	local low = { 100, 1100, 50, 50 }
	sx, sy = CamMath.resized(o1, { w = 600, h = 1200 }, { w = 600, h = 300 }, low)
	wx, wy = shown(low, sx, sy, 1, { w = 600, h = 300 })
	ok(sx == 0 and near(wy, strip) and near(wx, 50), `sharp shrink (y): a strip at the bottom ({wx} x {wy})`)
	-- both axes at once
	local corner = { 1100, 1100, 50, 50 }
	sx, sy = CamMath.resized(o1, { w = 1200, h = 1200 }, { w = 300, h = 300 }, corner)
	wx, wy = shown(corner, sx, sy, 1, { w = 300, h = 300 })
	ok(near(wx, strip) and near(wy, strip), `both axes: a corner shows ({wx} x {wy})`)
	-- zoom: board points scale; the strip is in screen points
	local z2 = { x = 0, y = 0, zoom = 2 }
	local far2 = { 550, 50, 25, 25 } -- screen 1100..1150, as `far`
	sx, sy = CamMath.resized(z2, { w = 1200, h = 600 }, { w = 300, h = 600 }, far2)
	wx = shown(far2, sx, sy, 2, { w = 300, h = 600 })
	ok(near(wx, strip), `at 200 % the strip is still {strip} screen points ({wx})`)
	local zq = { x = 0, y = 0, zoom = 0.25 }
	local wide = { 4400, 0, 4000, 400 } -- screen 1100..2100 at 25 %
	sx = CamMath.resized(zq, { w = 1200, h = 600 }, { w = 300, h = 600 }, wide)
	wx = shown(wide, sx, 0, 0.25, { w = 300, h = 600 })
	ok(near(wx, strip), `at 25 % a wide board shows a strip too ({wx})`)
	-- content smaller than the strip comes back whole
	local tiny = { 1100, 100, 10, 10 }
	sx = CamMath.resized(o1, { w = 1200, h = 600 }, { w = 300, h = 600 }, tiny)
	wx = shown(tiny, sx, 0, 1, { w = 300, h = 600 })
	ok(near(wx, 10), `small content comes back whole ({wx})`)
	local pt = { 1100, 100, 0, 0 }
	sx, sy = CamMath.resized(o1, { w = 1200, h = 600 }, { w = 300, h = 600 }, pt)
	ok(CamMath.meets(pt, { x = sx, y = sy, zoom = 1 }, { w = 300, h = 600 }), "a point lands inside")
	-- partially visible edges
	local edge = { 1180, 100, 120, 50 } -- 20 points in view at the right edge
	ok(CamMath.meets(edge, o1, { w = 1200, h = 600 }), "edge content counts as in view")
	sx, sy = CamMath.resized(o1, { w = 1200, h = 600 }, { w = 1195, h = 600 }, edge)
	wx = shown(edge, sx, sy, 1, { w = 1195, h = 600 })
	ok(sy == 0 and near(wx, CamMath.REACH_MIN) and sx == -(CamMath.REACH_MIN - 15),
		`a 20-point sliver cut to 15 comes back to a {CamMath.REACH_MIN}-point piece, no more ({sx}, {wx})`)
	sx = CamMath.resized(o1, { w = 1200, h = 600 }, { w = 300, h = 600 }, edge)
	wx = shown(edge, sx, 0, 1, { w = 300, h = 600 })
	ok(near(wx, CamMath.REACH_MIN), `a sharp shrink of a sliver: a piece to grab again ({wx})`)
	local leftedge = { -100, 100, 120, 50 } -- 20 points in view at the left
	sx = CamMath.resized(o1, { w = 1200, h = 600 }, { w = 300, h = 600 }, leftedge)
	ok(sx == 0, "content at the left edge stays put on a shrink from the right")
	-- ordinary resizes and deliberate pans are untouched
	sx, sy = CamMath.resized(o1, { w = 1200, h = 600 }, { w = 900, h = 500 }, { 100, 100, 200, 200 })
	ok(sx == 0 and sy == 0, "an ordinary shrink with the content still in view: the view stays")
	sx, sy = CamMath.resized({ x = -3000, y = 0, zoom = 1 }, { w = 1200, h = 600 }, { w = 300, h = 600 }, far)
	ok(sx == -3000 and sy == 0, "panned away before the shrink: still away")
	-- the area the panels leave (02: what shows beside them is what counts)
	local fx0, fy0, fx1, fy1 = CamMath.free_rect({ w = 1200, h = 800 }, { l = 290, t = 60, r = 0, b = 0 })
	ok(fx0 == 290 and fy0 == 60 and fx1 == 1200 and fy1 == 800, "free area beside a left panel")
	fx0, _, fx1 = CamMath.free_rect({ w = 300, h = 800 }, { l = 0, t = 0, r = 280, b = 0 })
	ok(fx0 == 0 and fx1 == 300, "a free slot under 40 points: the whole Canvas")
	-- 02's manual pan: Properties on the right (280), the tab narrowed 1200 > 700 > 420
	local A, Bx = { 0, 0, 1440, 900 }, { 1600, 0, 400, 800 }
	local PR = { l = 0, t = 0, r = 280, b = 0 }
	local pv = { x = 600, y = 100, zoom = 0.56 }
	local function free_w(b, x, y, zoom, s, ins)
		local f0, g0, f1, g1 = CamMath.free_rect(s, ins)
		local x0, y0 = b[1] * zoom + x, b[2] * zoom + y
		return math.min(x0 + b[3] * zoom, f1) - math.max(x0, f0), math.min(y0 + b[4] * zoom, g1) - math.max(y0, g0)
	end
	ok(CamMath.shows(pv, { A, Bx }, { w = 1200, h = 800 }, PR), "panned right: the frame shows beside Properties")
	local x7, y7 = CamMath.resized(pv, { w = 1200, h = 800 }, { w = 700, h = 800 }, { A, Bx }, PR)
	local w7, h7 = free_w(A, x7, y7, 0.56, { w = 700, h = 800 }, PR)
	ok(y7 == 100 and near(w7, strip) and h7 > 24, `700 wide, free 420: a strip beside Properties ({x7}: {w7}x{h7})`)
	local x4, y4 = CamMath.resized({ x = x7, y = y7, zoom = 0.56 }, { w = 700, h = 800 }, { w = 420, h = 800 }, { A, Bx }, PR)
	local w4 = free_w(A, x4, y4, 0.56, { w = 420, h = 800 }, PR)
	ok(near(w4, strip), `420 wide, free 140: still a strip ({x4}: {w4})`)
	-- the same with Properties on the left (02's PROPS_L) and the tab cut from the right
	local PL = { l = 290, t = 60, r = 0, b = 0 }
	local lv = { x = 900, y = 100, zoom = 0.56 } -- the frame from x 900 of 1200
	local xl = CamMath.resized(lv, { w = 1200, h = 800 }, { w = 700, h = 800 }, { A, Bx }, PL)
	local wl = free_w(A, xl, 100, 0.56, { w = 700, h = 800 }, PL)
	ok(near(wl, strip), `left panel, 700 wide: a strip in the free 410 ({xl}: {wl})`)
	-- content kept on the side a panel now covers: it comes out beside it
	local ux = CamMath.resized({ x = -600, y = 100, zoom = 0.56 }, { w = 1200, h = 800 }, { w = 700, h = 800 }, { A }, { l = 0, t = 0, r = 0, b = 0 })
	ok(ux == -600, "an ordinary shrink with the frame on the left: unchanged")
	-- a narrow free slot (44 points: a strip as wide as the slot)
	local slot = { l = 0, t = 0, r = 256, b = 0 }
	local sxs = CamMath.resized(pv, { w = 1200, h = 800 }, { w = 300, h = 800 }, { A }, slot)
	local wsl = free_w(A, sxs, 100, 0.56, { w = 300, h = 800 }, slot)
	ok(near(wsl, 44), `a 44-point slot: the frame fills it ({wsl})`)
	-- a deliberate pan with nothing beside the panels stays where it is
	local hid = { x = 1000, y = 100, zoom = 0.56 } -- the frame from x 1000: under Properties at 920..1200
	ok(not CamMath.shows(hid, { A, Bx }, { w = 1200, h = 800 }, PR), "frame only under Properties")
	local hx = CamMath.resized(hid, { w = 1200, h = 800 }, { w = 700, h = 800 }, { A, Bx }, PR)
	ok(hx == 1000, "content under a panel before: left alone")
	-- disconnected objects on both sides of a mostly empty box (02)
	local L1, R1 = { 0, 0, 100, 100 }, { 1900, 0, 100, 100 }
	local mid = { x = -400, y = 100, zoom = 1 } -- only the empty middle (board 400..1600) on a 1200 canvas
	ok(not CamMath.shows(mid, { L1, R1 }, { w = 1200, h = 800 }, nil), "the empty middle of a sparse board is not content")
	ok(CamMath.shows(mid, { { 0, 0, 2000, 100 } }, { w = 1200, h = 800 }, nil), "(though its union box would say so)")
	local mx = CamMath.resized(mid, { w = 1200, h = 800 }, { w = 600, h = 800 }, { L1, R1 }, nil)
	ok(mx == -400, "nothing showed: nothing pulled in")
	local rx, ry = CamMath.reach(mid, { L1, R1 }, { w = 1200, h = 800 }, nil)
	local wr = shown(R1, rx, ry, 1, { w = 1200, h = 800 })
	local wl1 = shown(L1, rx, ry, 1, { w = 1200, h = 800 })
	ok(wr > 0 or wl1 > 0, `reach brings the nearest object in (left {wl1}, right {wr})`)
	ok(math.abs(rx - mid.x) <= 800, "by the shorter way")
	-- one object showing at the right, the other far left: a shrink keeps the one that showed
	local one = { x = -1500, y = 100, zoom = 1 } -- R1 at 400..500, L1 off at -1500
	local ox = CamMath.resized(one, { w = 1200, h = 800 }, { w = 300, h = 800 }, { L1, R1 }, nil)
	local wo = shown(R1, ox, 100, 1, { w = 300, h = 800 })
	ok(near(wo, strip) and shown(L1, ox, 100, 1, { w = 300, h = 800 }) <= 0, `the right object comes back, the left stays off ({wo})`)
	-- auto view identity is by numbers
	ok(CamMath.same_view({ x = 1, y = 2, zoom = 0.5 }, { x = 1, y = 2, zoom = 0.5 }), "same view by value")
	ok(not CamMath.same_view({ x = 1.5, y = 2, zoom = 0.5 }, { x = 1, y = 2, zoom = 0.5 }), "a pan is not the auto view")
	ok(not CamMath.same_view({ x = 1, y = 2, zoom = 0.5 }, nil), "no auto view")
	-- first sight: a sliver of a layout pass is not a size to fit to
	ok(CamMath.FIT_MIN >= 40, "the first fit waits for a real size")
	-- within the uncovered area unless it's too small
	ok(not CamMath.first_whole({ w = 1600, h = 1000 }, { l = 60, t = 0, r = 292, b = 0 }), "a wide editor fits beside Properties")
	ok(CamMath.first_whole({ w = 500, h = 1000 }, { l = 60, t = 0, r = 292, b = 0 }), "too narrow beside Properties: the whole board")
	ok(CamMath.first_whole({ w = 1600, h = 150 }, { l = 0, t = 0, r = 0, b = 0 }), "too short: the whole board")
	ok(CamMath.first_whole({ w = 1600, h = 1000 }, nil), "no insets: the whole board")
	ok(not CamMath.first_whole({ w = 645, h = 1120 }, { l = 60, t = 0, r = 292, b = 0 }), "the lane 17 editor (645 wide) fits in the 293 left")
end

do -- grid segments: over content only, cut to each box
	local v = { x = 0, y = 0, zoom = 10 }
	local seg = CamMath.grid_segments(v, 200, 100, { { 2, 2, 3, 3 } })
	-- box 20..50 x 20..50: whole points 2, 3, 4 (x = 20.5, 30.5, 40.5) both ways
	ok(#seg == 6 * 4, "three lines each way inside the box: " .. #seg)
	for i = 1, #seg, 4 do
		ok(seg[i] >= 20 and seg[i + 2] <= 50 and seg[i + 1] >= 20 and seg[i + 3] <= 50, "segment inside the box")
	end
	ok(#CamMath.grid_segments(v, 200, 100, {}) == 0, "no content, no grid")
	ok(#CamMath.grid_segments(v, 200, 100, { { 50, 50, 10, 10 } }) == 0, "a box off the panel draws nothing")
	ok(#CamMath.grid_segments({ x = 0, y = 0, zoom = 3 }, 200, 100, { { 0, 0, 100, 100 } }) == 0, "nothing at 300 %")
	local clipped = CamMath.grid_segments(v, 200, 100, { { -100, -100, 1000, 1000 } })
	for i = 1, #clipped, 4 do
		ok(clipped[i + 1] >= 0 and clipped[i + 3] <= 100 and clipped[i] >= 0 and clipped[i + 2] <= 200, "a big box is cut to the panel")
	end
end

do -- the wheel policy
	local P = { wheel_zoom = false, invert_zoom = false }
	local k, f = CamMath.wheel_action({ dx = 0, dy = 10 }, P)
	ok(k == "pan" and f == -0, "plain wheel pans")
	local k2, a2, b2 = CamMath.wheel_action({ dx = 0, dy = 10, shift = true }, P)
	ok(k2 == "pan" and a2 == -10 and b2 == -0, "Shift pans sideways")
	local k3, f3 = CamMath.wheel_action({ dx = 0, dy = 10, ctrl = true }, P)
	ok(k3 == "zoom" and f3 < 1, "Ctrl wheel down zooms out")
	local _, f4 = CamMath.wheel_action({ dx = 0, dy = 10, ctrl = true }, { wheel_zoom = false, invert_zoom = true })
	ok(near(f4, f3), "pinch (Ctrl) is never inverted")
	local k5, f5 = CamMath.wheel_action({ dx = 0, dy = 10 }, { wheel_zoom = true, invert_zoom = false })
	ok(k5 == "zoom" and f5 < 1, "scroll wheel zoom")
	local _, f6 = CamMath.wheel_action({ dx = 0, dy = 10 }, { wheel_zoom = true, invert_zoom = true })
	ok(f6 > 1 and near(f6 * f5, 1), "inverted zoom direction")
	local k7 = CamMath.wheel_action({ dx = 0, dy = 10, shift = true }, { wheel_zoom = true, invert_zoom = false })
	ok(k7 == "pan", "Shift still pans with scroll wheel zoom")
	local k8, f8 = CamMath.wheel_action({ dx = 0, dy = -10, meta = true }, { wheel_zoom = false, invert_zoom = true })
	ok(k8 == "zoom" and f8 < 1, "Meta zoom follows the inversion")
	local _, f9 = CamMath.wheel_action({ dx = 0, dy = 1e6, ctrl = true }, P)
	ok(f9 == 0.5, "huge deltas clamp")
end

do -- rounding: moves, sizes, drawing
	ok(CamMath.px(10.4, true) == 10 and CamMath.px(10.456, false) == 10.46, "px: whole or hundredths")
	local dx, dy = CamMath.move_delta(3.3, -2.6, { 10.4, 20.2 }, true)
	ok(10.4 + dx == 14 and near(20.2 + dy, 18), "move lands the top-left on whole points")
	local ndx, ndy = CamMath.move_delta(3.333, -2.666, { 10.4, 20.2 }, false)
	ok(ndx == 3.33 and ndy == -2.67, "move without snapping keeps hundredths")
	local r = CamMath.draw_rect(10.6, 20.2, -5.4, 7.9, true)
	ok(r[1] == 5 and r[2] == 20 and r[3] == 6 and r[4] == 8, "drawn rect, negative width, whole points")
	local r2 = CamMath.draw_rect(10.6, 20.2, -5.4, 7.9, false)
	ok(r2[1] == 5.2 and r2[2] == 20.2 and near(r2[3], 5.4) and near(r2[4], 7.9), "drawn rect unsnapped")
	local l = CamMath.draw_line(10.2, 20.9, 50.7, 20.1, true)
	ok(l[1] == 10.5 and l[2] == 20.5 and l[3] == 50.5 and l[4] == 20.5, "line ends on pixel centres")
	local x, y, w, h, geo = CamMath.line_box(l, true)
	ok(x == 10 and y == 20 and w == 41 and h == 1 and geo == "M0.5 0.5 L40.5 0.5", "horizontal line box and half-point path: " .. geo)
	local x2, y2, w2, h2, geo2 = CamMath.line_box({ 0, 0, 30.25, 40.5 }, false)
	ok(x2 == 0 and y2 == 0 and w2 == 30.25 and h2 == 40.5 and geo2 == "M0 0 L30.25 40.5", "unsnapped line keeps its ends")
	local _, _, w3, h3 = CamMath.line_box({ 5, 5, 5, 5 }, false)
	ok(w3 == 1 and h3 == 1, "a dot line still has a 1 x 1 box")
end

do -- the pixel grid
	ok(CamMath.grid_alpha(4) == 0 and CamMath.grid_alpha(3) == 0, "hidden at 400 % and below")
	ok(near(CamMath.grid_alpha(4.75), 0.5) and CamMath.grid_alpha(5.5) == 1 and CamMath.grid_alpha(25) == 1, "fades in to 550 %")
	local xs, ys = CamMath.grid_lines({ x = 0, y = 0, zoom = 2 }, 800, 600)
	ok(#xs == 0 and #ys == 0, "no lines at 200 %")
	local v = { x = 3.3, y = -7.25, zoom = 8 }
	xs, ys = CamMath.grid_lines(v, 800, 600)
	ok(#xs == 100 and #ys == 75, "one line per Canvas point: " .. #xs .. " x " .. #ys)
	for _, x in xs do
		ok(x % 1 == 0.5 and x >= 0 and x <= 800.5, "crisp vertical line")
	end
	local xs2 = CamMath.grid_lines(v, 800, 600)
	ok(table.concat(xs, ",") == table.concat(xs2, ","), "a still view draws the same lines (no jitter)")
	local wide = CamMath.grid_lines({ x = 0, y = 0, zoom = 4.01 }, 3840, 2160)
	ok(#wide < 1000, "bounded line count on a 4K panel")
end

do -- equal-spacing snaps can be left out
	local Model = {
		xs_of = function(b) return { b[1], b[1] + b[3] / 2, b[1] + b[3] } end,
		ys_of = function(b) return { b[2], b[2] + b[4] / 2, b[2] + b[4] } end,
	}
	function Model.snap1(vals, lines, thr)
		local best = nil
		for _, v in vals do
			for _, l in lines do
				local d = l - v
				if math.abs(d) <= thr and (best == nil or math.abs(d) < math.abs(best)) then
					best = d
				end
			end
		end
		return best
	end
	local t = { boxes = { { 0, 0, 10, 10 }, { 100, 0, 10, 10 } }, parent = nil }
	local dx = CamMath.snap_edges(Model, { 12, 0, 10, 10 }, t, 5)
	ok(dx == -2, "edges still snap without equal spacing")
	local dx2 = CamMath.snap_edges(Model, { 50, 50, 10, 10 }, t, 5)
	ok(dx2 == 0, "nothing near: no snap")
end

-- cam_glide ------------------------------------------------------------------
local function clock()
	local c = { t = 0, frames = {} }
	c.ui = {
		now = function() return c.t end,
		next_frame = function(fn)
			table.insert(c.frames, fn)
			return true
		end,
		after = function() error("timers unused when next_frame exists") end,
	}
	function c.run(dt, max)
		local n = 0
		while #c.frames > 0 and n < (max or 10000) do
			local fns = c.frames
			c.frames = {}
			c.t += dt
			for _, f in fns do
				f(nil, dt)
			end
			n += 1
		end
		return n
	end
	return c
end
local function glider(enabled)
	local c = clock()
	local view = { x = 0, y = 0, zoom = 1 }
	local state = { peek = function() return view end }
	local g = Glide.new(c.ui, state, function(x, y, z)
		view = { x = x, y = y, zoom = z }
	end, function() return enabled ~= false end)
	return g, c, function() return view end
end

do -- a 1000 pt/s drag released in motion glides velocity x 0.3 s
	local g, c, cur = glider()
	g.begin()
	for _ = 1, 12 do
		c.t += 8
		g.sample(8, 0)
	end
	ok(g.release(c.t), "fling starts")
	local rx = g.remaining()
	ok(near(rx, 300, 1e-3), "remaining = v * tau: " .. rx)
	local frames = c.run(1000 / 120)
	ok(not g.active(), "glide ends")
	ok(cur().x > 295 and cur().x <= 300.001, "travels ~300 pt: " .. cur().x)
	ok(frames > 30 and frames < 200, "ends in time: " .. frames .. " frames")
end

do -- frame drops do not change the distance
	local g, c, cur = glider()
	g.begin()
	for _ = 1, 12 do
		c.t += 8
		g.sample(0, -8)
	end
	ok(g.release(c.t), "fling up")
	c.run(50)
	ok(cur().y < -295 and cur().y >= -300.001, "same distance at 20 fps: " .. cur().y)
end

do -- held still before the release, too slow, disabled: no glide
	local g, c = glider()
	g.begin()
	for _ = 1, 12 do
		c.t += 8
		g.sample(8, 0)
	end
	ok(not g.release(c.t + 60), "pointer held still 60 ms: no throw")
	g.begin()
	for _ = 1, 12 do
		c.t += 8
		g.sample(2, 0)
	end
	ok(not g.release(c.t), "250 pt/s is under the 400 minimum")
	local g2, c2 = glider(false)
	g2.begin()
	for _ = 1, 12 do
		c2.t += 8
		g2.sample(8, 0)
	end
	ok(not g2.release(c2.t), "momentum off")
	g.begin()
	g.sample(50, 0)
	ok(not g.release(c.t), "one sample is not a gesture")
end

do -- capped speed and cancel
	local g, c, cur = glider()
	g.begin()
	for _ = 1, 10 do
		c.t += 8
		g.sample(200, 0)
	end
	ok(g.release(c.t), "fast fling")
	ok(near(g.remaining(), 6000 * 0.3, 1e-6), "capped at 6000 pt/s")
	c.run(1000 / 120, 3)
	local at = cur().x
	ok(g.cancel(), "cancel stops a running glide")
	c.run(1000 / 120)
	ok(cur().x == at, "nothing moves after cancel")
	ok(not g.cancel(), "cancel when idle says so")
end

do -- velocity: least squares over the newest 60 ms only
	local times, vals = table.create(32, 0), table.create(32, 0)
	-- old slow samples then a fast recent run
	local head, count = 0, 0
	local function push(t, v)
		times[head + 1], vals[head + 1] = t, v
		head = (head + 1) % 32
		count = math.min(count + 1, 32)
	end
	push(0, 0)
	push(100, 1)
	push(200, 2)
	for i = 1, 6 do
		push(200 + i * 10, 2 + i * 20)
	end
	local v = Glide.velocity(times, vals, count, head, 260)
	ok(near(v, 2000, 1e-6), "recent velocity only: " .. v)
end

-- cam_prefs ------------------------------------------------------------------
do
	local value = {}
	Prefs.use({ get = function() return value end, peek = function() return value end, set = function(_, v) value = v end })
	ok(Prefs.peek("pixel_grid") == true and Prefs.peek("wheel_zoom") == false and Prefs.peek("big_nudge") == 10, "the format's defaults")
	ok(Prefs.set("big_nudge", 8.333) == 8.33 and Prefs.peek("big_nudge") == 8.33, "nudge in hundredths")
	ok(Prefs.set("small_nudge", 0) == 0.01, "nudge has a floor")
	ok(Prefs.set("small_nudge", 5000) == 1000, "and a ceiling")
	ok(not pcall(Prefs.set, "small_nudge", "2"), "a string is refused")
	ok(not pcall(Prefs.set, "zoom_speed", 2), "an unknown key is refused")
	ok(Prefs.toggle("momentum") == false and value.momentum == false, "toggle writes the store")
	value = { pixel_grid = "yes", big_nudge = 0 / 0, snap_objects = false }
	ok(Prefs.peek("pixel_grid") == true and Prefs.peek("big_nudge") == 10 and Prefs.peek("snap_objects") == false, "a damaged store reads as defaults")
	Prefs.reset()
	ok(next(value) == nil and Prefs.peek("snap_objects") == true, "reset")
	local snap = Prefs.snapshot()
	ok(snap.small_nudge == 1 and snap.invert_zoom == false, "snapshot")
end

do -- zeron.store answers later: a set shows up after Zeron echoes it
	local shown, sent = {}, {}
	Prefs.use({
		get = function() return shown end,
		peek = function() return shown end,
		set = function(_, v) table.insert(sent, v) end,
	})
	local function echo() shown = sent[#sent] end
	ok(Prefs.toggle("pixel_grid") == false and Prefs.peek("pixel_grid") == false, "the set reads back at once")
	ok(Prefs.toggle("snap_pixels") == false, "a second toggle before the echo")
	ok(sent[2].pixel_grid == false and sent[2].snap_pixels == false, "builds on the first (runtime: two quick toggles lost one)")
	ok(Prefs.get("pixel_grid") == false, "reactive reads see it too")
	echo()
	ok(Prefs.peek("pixel_grid") == false and Prefs.peek("snap_pixels") == false, "after the echo")
	shown = { pixel_grid = true } -- another window changed it
	ok(Prefs.peek("pixel_grid") == true, "once landed, the store is the truth again")
	Prefs.reset()
	ok(Prefs.peek("pixel_grid") == true and Prefs.peek("snap_pixels") == true, "reset reads back at once")
	echo()
	ok(next(shown) == nil, "reset sent")
	Prefs.use({ get = function() return {} end, peek = function() return {} end, set = function() end })
	ok(Prefs.peek("momentum") == true, "use() drops a pending write")
	-- lanes 05/06's offline host: a shared state with no peek (zeron.store's
	-- peek then fails); reads go through get instead of erroring
	local held = { pixel_grid = true }
	local nopeek = {
		get = function() return held end,
		peek = function() error("attempt to call missing method 'peek' of table") end,
		set = function(_, v) held = v end,
	}
	Prefs.use(nopeek)
	ok(Prefs.peek("pixel_grid") == true and Prefs.get("pixel_grid") == true, "a store that can't peek is read with get")
	Prefs.set("momentum", false)
	ok(held.momentum == false and Prefs.peek("momentum") == false, "and still written")
	Prefs.use({ get = function() return {} end, peek = function() return {} end, set = function() end })
end

-- cam.attach on a fake ui ----------------------------------------------------
local function fake_state(v)
	local s = { v = v }
	function s:get() return self.v end
	function s:peek() return self.v end
	function s:set(x) self.v = x end
	return s
end
local function path()
	local p = { ops = {} }
	function p:move(x, y) table.insert(self.ops, { "M", x, y }) return self end
	function p:line(x, y) table.insert(self.ops, { "L", x, y }) return self end
	function p:rect(...) table.insert(self.ops, { "R", ... }) return self end
	function p:ellipse(...) table.insert(self.ops, { "E", ... }) return self end
	return p
end
local c0 = clock()
local alt = fake_state(false)
local fui = {
	use_state = fake_state,
	state = function(_, v) return fake_state(v) end,
	now = c0.ui.now,
	next_frame = c0.ui.next_frame,
	after = c0.ui.after,
	path = path,
	modifiers = { alt = alt },
	canvas = function(p) return p end,
	div = function(p) p.kind = "div" return p end,
	row = function(p) p.kind = "row" return p end,
	column = function(p) p.kind = "column" return p end,
	component = function(fn) return function() return fn() end end,
}
local toasts = {}
local reduce_agent = false
local function load(src, extra)
	local fn = assert(loadstring(src))
	setfenv(fn, setmetatable({
		require = function(name)
			if name == "./pointer" or name == "../pointer" then return { ui = fui } end
			if name == "./cam_prefs" or name == "../cam_prefs" then return Prefs end
			if name == "./cam_math" then return CamMath end
			if name == "./cam_glide" then return Glide end
			if name == "./look" then return { of = function(d) return { canvas = if d then "#0e0e10" else "#f4f4f5" } end, UI = "Inter" } end
			if name == "./agent_fx" then return { reduced = function() return reduce_agent end } end
			if name == "./toast" then return { show = function(o) table.insert(toasts, o.title) end } end
			if extra and extra[name] then return extra[name] end
			error("unexpected require " .. name)
		end,
	}, { __index = getfenv() }))
	return fn()
end
local Cam = load(cam_src)

local view = fake_state({ x = 0, y = 0, zoom = 1 })
local size = fake_state({ w = 800, h = 600 })
local wheel_calls = {}
local cancels = 0
local look = { board = "#f4f4f5", accent = "#4f5bff", marquee = "#4f5bff1f" }
local cam = Cam.attach({
	view = view,
	size = size,
	present = function(x, y, z) view:set({ x = x, y = y, zoom = z }) end,
	cancel_wheel = function() cancels += 1 end,
	wheel = function(f, x, y) table.insert(wheel_calls, { f, x, y }) end,
	lo = 0.02,
	hi = 25,
	look = function() return look end,
	tab_id = "t1",
})

do -- reduced motion: the preference and the window's
	ok(Cam.reduced() == false, "motion allowed by default")
	reduce_agent = true
	ok(Cam.reduced() == true, "window reduced motion")
	reduce_agent = false
	Prefs.set("reduce_motion", true)
	ok(Cam.reduced() == true, "camera preference")
end

do -- the zoom tool (reduced motion: commands jump)
	ok(cam.key({ key = "z" }) == true and cam.zooming(), "Z holds the zoom tool")
	ok(cam.press({ local_x = 200, local_y = 100 }) == true, "the zoom tool takes the press")
	ok(cam.release({}) == true, "and the release")
	local v = view:peek()
	ok(v.zoom == 1.5 and near(v.x, -100) and near(v.y, -50), "Z click zooms in about the pointer")
	ok(near((200 - v.x) / v.zoom, 200) and near((100 - v.y) / v.zoom, 100), "anchor kept")
	ok(cam.press({ local_x = 400, local_y = 300, alt = true }), "Alt press")
	cam.release({})
	ok(view:peek().zoom == 1, "Alt click zooms out")
	-- a drag zooms to the region
	view:set({ x = 0, y = 0, zoom = 1 })
	cam.press({ local_x = 100, local_y = 100 })
	ok(cam.move({ local_x = 300, local_y = 250 }) == true, "dragging the region")
	cam.release({})
	v = view:peek()
	ok(v.zoom == 4, "region 200 x 150 fills 800 x 600: " .. v.zoom)
	ok(near(v.x + 200 * 4, 400) and near(v.y + 175 * 4, 300), "region centred")
	-- a tiny drag is a click
	view:set({ x = 0, y = 0, zoom = 1 })
	cam.press({ local_x = 100, local_y = 100 })
	cam.move({ local_x = 102, local_y = 101 })
	cam.release({})
	ok(view:peek().zoom == 1.5, "a 3 pt drag is a click")
	cam.key_up("z")
	ok(not cam.zooming() and cam.press({ local_x = 1, local_y = 1 }) == false, "Z let go: presses are the canvas's again")
	ok(cam.key({ key = "z", cmd = true }) == false, "Ctrl+Z is not the zoom tool")
	ok(cam.key({ key = "z", editing = true }) == false, "typing z is not the zoom tool")
	cam.key({ key = "z" })
	cam.blur()
	ok(not cam.zooming(), "focus lost drops the tool")
end

do -- tool layer draws the lens and the region
	cam.key({ key = "z" })
	cam.move({ local_x = 50, local_y = 60 })
	local c = { n = 0 }
	function c:rect() self.n += 1 end
	function c:stroke() self.n += 1 end
	function c:line() self.n += 1 end
	cam.tool_layer().draw(c, 800, 600)
	ok(c.n >= 5, "magnifier drawn while Z is held")
	cam.key_up("z")
	c.n = 0
	cam.tool_layer().draw(c, 800, 600)
	ok(c.n == 0, "nothing once released")
end

do -- eased commands go through the wheel animation
	Prefs.set("reduce_motion", false)
	view:set({ x = 10, y = 20, zoom = 1 })
	wheel_calls = {}
	cam.zoom_to(2)
	ok(#wheel_calls == 1 and near(wheel_calls[1][1], 2), "zoom to 200 % eases via the wheel")
	-- the wheel's similarity about its anchor lands on the anchored target
	local f, ax, ay = wheel_calls[1][1], wheel_calls[1][2], wheel_calls[1][3]
	local tx, ty = CamMath.anchored({ x = 10, y = 20, zoom = 1 }, 2, 400, 300)
	ok(near(ax + (10 - ax) * f, tx) and near(ay + (20 - ay) * f, ty), "eased path ends on the exact view")
	wheel_calls = {}
	cam.go(55, 66, 1)
	ok(#wheel_calls == 0 and view:peek().x == 55, "a pure pan jumps")
	cam.zoom_to(2, 0, 0, false)
	ok(#wheel_calls == 0 and view:peek().zoom == 2, "animate = false jumps")
end

do -- wheel preferences reach the canvas
	local zooms, pans = {}, {}
	local function w(f) table.insert(zooms, f) end
	local function p(dx, dy) table.insert(pans, { dx, dy }) end
	cam.on_wheel({ dx = 0, dy = 30, local_x = 1, local_y = 1 }, w, p)
	ok(#pans == 1 and #zooms == 0, "wheel pans by default")
	Prefs.set("wheel_zoom", true)
	cam.on_wheel({ dx = 0, dy = 30, local_x = 1, local_y = 1 }, w, p)
	ok(#zooms == 1 and zooms[1] < 1, "scroll wheel zoom")
	Prefs.set("invert_zoom", true)
	cam.on_wheel({ dx = 0, dy = 30, local_x = 1, local_y = 1 }, w, p)
	ok(zooms[2] > 1, "inverted")
	Prefs.reset()
	cam.on_wheel({ dx = 0, dy = 0, local_x = 1, local_y = 1 }, w, p)
	ok(#pans == 1, "a zero delta does nothing")
end

do -- momentum through the canvas hooks; any view change cancels it
	view:set({ x = 0, y = 0, zoom = 1 })
	cam.begin()
	for _ = 1, 12 do
		c0.t += 8
		cam.sample(-10, 0)
		view:set({ x = view:peek().x - 10, y = 0, zoom = 1 })
	end
	ok(cam.fling() and cam.gliding(), "a fast hand pan glides")
	c0.run(1000 / 120, 4)
	ok(view:peek().x < -120, "the glide keeps moving the view")
	cam.stop()
	ok(not cam.gliding(), "a press, wheel or set_view stops it")
	Prefs.set("momentum", false)
	cam.begin()
	for _ = 1, 12 do
		c0.t += 8
		cam.sample(-10, 0)
	end
	ok(not cam.fling(), "momentum preference off")
	Prefs.reset()
	Prefs.set("reduce_motion", true)
	cam.begin()
	for _ = 1, 12 do
		c0.t += 8
		cam.sample(-10, 0)
	end
	ok(not cam.fling(), "reduced motion: no glide")
	Prefs.reset()
end

do -- camera API (pages)
	local api = cam.api
	view:set({ x = 1, y = 2, zoom = 3 })
	local g = api.get()
	ok(g.x == 1 and g.y == 2 and g.zoom == 3, "get")
	g.x = 99
	ok(view:peek().x == 1, "get returns a copy")
	cam.begin()
	for _ = 1, 12 do
		c0.t += 8
		cam.sample(20, 0)
	end
	cam.fling()
	local before = cancels
	api.set({ x = -50, y = -60, zoom = 0.5 })
	ok(not cam.gliding() and cancels > before, "set cancels glide and wheel first")
	c0.run(1000 / 120)
	local v = view:peek()
	ok(v.x == -50 and v.y == -60 and v.zoom == 0.5, "the previous page's motion cannot move the new view")
	api.set({ x = 0, y = 0, zoom = 1000 })
	ok(view:peek().zoom == 25, "set clamps the zoom")
	ok(not pcall(api.set, { x = 0 / 0, y = 0, zoom = 1 }), "NaN refused")
	ok(not pcall(api.set, { x = 0, y = 0, zoom = 0 }), "zero zoom refused")
	ok(not pcall(api.set, nil), "nil refused")
	view:set({ x = 0, y = 0, zoom = 1 })
	wheel_calls = {}
	api.step(1)
	ok(#wheel_calls == 1 and near(wheel_calls[1][1], 1.5), "step eases to the next level")
end

do -- keys toggle the grid and pixel snapping, with the format's toasts
	toasts = {}
	ok(cam.key({ key = '"', shift = true }) and Prefs.peek("pixel_grid") == false, "Shift+' hides the pixel grid")
	ok(toasts[1] == "Pixel grid hidden", "toast")
	ok(cam.key({ key = "'", code = "Quote", shift = true, cmd = true }) and Prefs.peek("snap_pixels") == false, "Ctrl+Shift+' turns off pixel snapping")
	ok(toasts[2] == "Snap to pixel grid disabled", "toast 2")
	ok(cam.key({ key = "'" }) == false, "a bare quote is left alone")
	Prefs.reset()
end

do -- pixel grid layer
	local strokes = {}
	local c = { stroke = function(_, p, color, w) table.insert(strokes, { p = p, color = color, w = w }) end }
	view:set({ x = 0, y = 0, zoom = 8 })
	cam.grid_layer().draw(c, 800, 600)
	ok(#strokes == 2 and strokes[1].w == 1 and strokes[1].p == strokes[2].p, "one path stroked light then dark at 800 %")
	ok(#strokes[1].p.ops == 2 * (100 + 75), "a line per point inside the panel: " .. #strokes[1].p.ops)
	-- runtime: one theme colour (white in the dark theme) vanished on white
	-- screens; the file format darkens light pixels and lightens dark ones
	ok(strokes[1].color == "#ffffff26" and strokes[2].color == "#00000026", "light and dark at 15 %: " .. strokes[1].color .. " " .. strokes[2].color)
	strokes = {}
	cam.grid_layer(function() return { { 10, 10, 20, 5 } } end).draw(c, 800, 600)
	ok(#strokes == 2 and #strokes[1].p.ops == 2 * (20 + 5), "cut to the content boxes: " .. #strokes[1].p.ops)
	strokes = {}
	cam.grid_layer(function() return {} end).draw(c, 800, 600)
	ok(#strokes == 0, "an empty canvas has no grid")
	strokes = {}
	view:set({ x = 0, y = 0, zoom = 4.75 })
	cam.grid_layer().draw(c, 800, 600)
	ok(strokes[1].color == "#ffffff13", "fading in: " .. tostring(strokes[1] and strokes[1].color))
	strokes = {}
	view:set({ x = 0, y = 0, zoom = 3 })
	cam.grid_layer().draw(c, 800, 600)
	ok(#strokes == 0, "nothing at 300 %")
	Prefs.set("pixel_grid", false)
	view:set({ x = 0, y = 0, zoom = 8 })
	cam.grid_layer().draw(c, 800, 600)
	ok(#strokes == 0, "hidden by the preference")
	Prefs.reset()
end

do -- hooks used by canvas.luau's move, resize and draw code
	ok(Cam.nudge(false) == 1 and Cam.nudge(true) == 10, "default nudges")
	Prefs.set("big_nudge", 8)
	ok(Cam.nudge(true) == 8, "big nudge from the preference")
	ok(Cam.px(3.6) == 4, "snapped px")
	Prefs.set("snap_pixels", false)
	ok(Cam.px(3.6) == 3.6, "unsnapped px")
	local node = {}
	local x, y = Cam.line_place(node, { 1.25, 2, 11.25, 2 })
	ok(x == 1.25 and y == 2 and node.width == 10 and node.height == 1, "line placed unsnapped")
	Prefs.set("spacing_hints", false)
	local g = Cam.guides({ lines = { 1 }, gaps = { 2 } })
	ok(#g.gaps == 0 and #g.lines == 1, "spacing hints hidden")
	ok(Cam.guides(nil) == nil, "no guides stays none")
	Prefs.set("snap_spacing", false)
	local usedBox = false
	local Model = { snap_box = function() usedBox = true return 0, 0 end, xs_of = function(b) return { b[1] } end, ys_of = function(b) return { b[2] } end, snap1 = function() return nil end }
	Cam.snap_box(Model, { 0, 0, 1, 1 }, { boxes = {} }, 5)
	ok(not usedBox, "equal-spacing off uses edges only")
	Prefs.reset()
	Cam.snap_box(Model, { 0, 0, 1, 1 }, { boxes = {} }, 5)
	ok(usedBox, "equal-spacing on uses Model.snap_box")
	ok(Cam.snap_objects() == true, "snap to objects default")
end

-- the extension (palette, menu, inspector) -------------------------------------
do
	local Kit = {
		check = function(_L, o) return { kind = "check", o = o } end,
		num = function(_L, o) return { kind = "num", o = o } end,
		text = function(_L, s) return { kind = "text", s = s } end,
		button = function(_L, o) return { kind = "button", o = o } end,
		section = function(_L, title, _a, body) return { kind = "section", title = title, body = body } end,
	}
	local Ext = load(ext_src, { ["../cam"] = Cam })
	local zoomed = nil
	local api = { camera = { zoom_to = function(z) zoomed = z end } }
	local ctx = {
		api = function() return api end,
		L = {},
		Kit = Kit,
		toast = function(t) table.insert(toasts, t) end,
	}
	local acts = {}
	Ext.actions(ctx, function(a) table.insert(acts, a) end)
	local by = {}
	for _, a in acts do
		ok(a.section == "View" and type(a.run) == "function", "palette rows in View")
		by[a.label] = a
	end
	ok(by["Zoom to 50%"] and by["Zoom to 100%"] and by["Zoom to 200%"] and by["Zoom to region"], "quick zoom set")
	-- runtime: the hub reported "Hide pixel grid reuses ⇧+' of Pixel grid";
	-- every combo is listed once, by the action or by `shortcuts`
	local combos = {}
	local function list(label, keys)
		local parts = {}
		for i, k in keys do
			parts[i] = string.lower(k)
		end
		table.sort(parts)
		local c = table.concat(parts, "+")
		ok(combos[c] == nil, `{label}: {c} listed once`)
		combos[c] = label
	end
	for _, a in acts do
		if a.keys then
			list(a.label, a.keys)
		end
	end
	for _, r in Ext.shortcuts do
		ok(type(r.label) == "string" and #r.keys > 0, "a shortcuts row")
		list(r.label, r.keys)
	end
	-- lane 05: Ctrl at the press is Deep box select (Ctrl+Drag); the camera's
	-- is Ctrl held while a move is under way, a different row
	ok(combos["ctrl+drag"] == nil, "Ctrl+Drag is left to Deep box select")
	ok(combos["drag+hold ctrl"] == "Skip snapping while moving", "skip snapping: hold Ctrl during a move")
	ok(by["Canvas settings"] and by["Canvas settings"].icon == "sliders", "Canvas settings in the palette")
	ok(by["Zoom to 100%"].keys == nil, "Ctrl+0 is the shell's Zoom to 100% row already")
	ok(combos["click+z"] and combos["alt+click+z"] and combos["drag+z"] and combos["drag+hold ctrl"] and combos["'+⇧"] and combos["'+ctrl+⇧"], "the zoom tool, grid and snap keys are all listed")
	by["Zoom to 200%"].run()
	ok(zoomed == 2, "Zoom to 200% runs the camera")
	ok(by["Hide pixel grid"] and by["Turn off snap to pixel grid"] and by["Use scroll wheel to zoom"], "toggles say what they do")
	by["Use scroll wheel to zoom"].run()
	ok(Prefs.peek("wheel_zoom") == true, "palette toggle")
	acts = {}
	Ext.actions(ctx, function(a) table.insert(acts, a) end)
	local found = false
	for _, a in acts do
		found = found or a.label == "Use scroll wheel to pan"
	end
	ok(found, "the label follows the state")
	api = nil
	ok(by["Zoom to 50%"].why() == "Open a design first", "disabled without a canvas")
	by["Zoom to 50%"].run() -- no crash without a canvas
	Prefs.reset()
	-- context menu: only on the empty canvas
	local rows = {}
	local function add(label, short, fn, o) table.insert(rows, { label = label, fn = fn, checked = o and o.checked }) end
	Ext.context_menu(ctx, { "n1" }, add, function() end)
	ok(#rows == 0, "no camera rows on a selection")
	Ext.context_menu(ctx, {}, add, function() end)
	ok(#rows == 4 and rows[1].checked == true and rows[1].label == "Show pixel grid", "three checked toggles on the empty canvas")
	ok(rows[4].label == "Canvas settings" and rows[4].checked == nil, "then Canvas settings (the format's Settings row)")
	rows[3].fn()
	ok(Prefs.peek("snap_objects") == false, "menu toggles snap to objects")
	Prefs.reset()
	-- inspector
	ok(Ext.inspector(ctx, { "n1" }) == nil, "no Canvas section with a selection")
	ok(Ext.inspector(ctx, {}) == nil, "nor before Canvas settings asks for it")
	-- runtime: the properties panel shows only with a selection, so the
	-- section was never seen; Canvas settings opens it with nothing selected
	local selected = { "n1" }
	ctx.source = { selection = { peek = function() return selected end, get = function() return selected end, set = function(_, v) selected = v end } }
	rows[4].fn()
	ok(#selected == 0 and Cam.prefs_panel():peek() == true, "Canvas settings clears the selection and asks for the panel")
	local node = Ext.inspector(ctx, {})
	ok(node and node.id == "camera-prefs" and node[1].title == "Canvas", "Canvas section when nothing is selected")
	local body = node[1].body
	local nums, checksN = 0, 0
	for _, r in body do
		if r[1] and r[1].kind == "check" then
			checksN += 1
			-- runtime: a column with items = "center" centred the checks
			ok(r.kind == "row" and r.justify == "start", "a check row is left-aligned")
		end
		if r[2] and r[2][1] and r[2][1].kind == "num" then
			nums += 1
			local o = r[2][1].o
			o.set(2.5)
		end
	end
	ok(checksN == #Prefs.ORDER and nums == 2, "every preference has a control")
	ok(Prefs.peek("small_nudge") == 2.5 and Prefs.peek("big_nudge") == 2.5, "nudge fields write the preferences")
	Prefs.reset()
end

do -- an untouched automatic view: refit on a shrink and on growth back within the first fit's size
	local home = { w = 1200, h = 800 }
	local R = CamMath.refits
	ok(R({ w = 1200, h = 800 }, { w = 640, h = 800 }, home), "narrowed: refit")
	ok(R({ w = 640, h = 800 }, { w = 1200, h = 800 }, home), "grown back to the first size: refit")
	ok(R({ w = 640, h = 800 }, { w = 940, h = 800 }, home), "grown part way back: refit")
	ok(not R({ w = 1200, h = 800 }, { w = 1200, h = 2400 }, home), "stretched past a clipped edge: kept")
	ok(R({ w = 1200, h = 2400 }, { w = 1200, h = 800 }, home), "and back: refit")
	ok(not R({ w = 1200, h = 800 }, { w = 1440, h = 900 }, home), "maximised past the first size: kept")
	ok(not R({ w = 640, h = 800 }, { w = 1440, h = 800 }, home), "grown past the first width: kept")
	ok(not R({ w = 1200, h = 800 }, { w = 900, h = 2400 }, home), "narrower but over tall: kept")
	ok(R({ w = 1200, h = 800 }, { w = 900, h = 700 }, home), "smaller both ways: refit")
	ok(not R({ w = 1200, h = 800 }, { w = 40, h = 800 }, home), "a sliver: kept")
	ok(not R({ w = 640, h = 800 }, { w = 1200, h = 800 }, nil), "no first fit (a saved view): no refit on growth")
	ok(R({ w = 1200, h = 800 }, { w = 640, h = 800 }, nil), "no home: a shrink still refits")
	-- repeated: each step judged on its own
	local sizes = { { 1200, 800 }, { 640, 800 }, { 1200, 800 }, { 640, 800 }, { 1200, 800 }, { 1200, 2400 }, { 1200, 800 } }
	local want = { true, true, true, true, false, true }
	for i = 2, #sizes do
		local a, b = sizes[i - 1], sizes[i]
		ok(R({ w = a[1], h = a[2] }, { w = b[1], h = b[2] }, home) == want[i - 1], `repeated grow and shrink, step {i}`)
	end
end

do -- resized in one pass lands where the two passes did (what showed, then reach over all)
	local function two_pass(v, old, new, boxes, ins)
		local fx0, fy0, fx1, fy1 = CamMath.free_rect(old, ins)
		local before, any = {}, false
		for i, b in boxes do
			local z = v.zoom
			local x0, y0 = b[1] * z + v.x, b[2] * z + v.y
			local x1, y1 = x0 + b[3] * z, y0 + b[4] * z
			local ox = math.min(x1, fx1) - math.max(x0, fx0)
			local oy = math.min(y1, fy1) - math.max(y0, fy0)
			if (ox > 0 or (ox == 0 and x0 > fx0 and x0 < fx1)) and (oy > 0 or (oy == 0 and y0 > fy0 and y0 < fy1)) then
				before[i] = { ox, oy }
				any = true
			end
		end
		if not any then
			return v.x, v.y
		end
		return CamMath.reach(v, boxes, new, ins, before)
	end
	local seed = 7
	local function rnd(a, b)
		seed = (seed * 1103515245 + 12345) % 2147483648
		return a + (b - a) * seed / 2147483648
	end
	local same = 0
	for _ = 1, 3000 do
		local boxes = {}
		for _ = 1, math.floor(rnd(1, 7)) do
			local w = if rnd(0, 1) < 0.1 then 0 else rnd(0, 600)
			table.insert(boxes, { rnd(-1500, 2500), rnd(-1000, 1500), w, rnd(0, 400) })
		end
		local v = { x = rnd(-800, 800), y = rnd(-500, 500), zoom = ({ 0.05, 0.25, 1, 2, 8 })[math.floor(rnd(1, 6))] }
		local old = { w = rnd(100, 1600), h = rnd(100, 1000) }
		local new = { w = rnd(20, 1600), h = rnd(20, 1000) }
		local ins = if rnd(0, 1) < 0.5 then nil else { l = rnd(0, 300), t = rnd(0, 80), r = rnd(0, 300), b = 0 }
		local ax, ay = CamMath.resized(v, old, new, boxes, ins)
		local bx, by = two_pass(v, old, new, boxes, ins)
		if ax == bx and ay == by then
			same += 1
		end
	end
	ok(same == 3000, `resized one pass equals two passes ({same}/3000)`)
end

print(`cam_test ok ({checks} checks)`)
