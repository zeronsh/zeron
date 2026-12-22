-- Pure camera arithmetic for the Design canvas (no ui, no state): zoom
-- steps, the wheel policy, zoom to region, pixel rounding for moves, sizes and
-- drawing, and the pixel grid's lines. A view is { x, y, zoom }: a Canvas
-- point p shows at x + p * zoom on screen.
local M = {}

M.STEPS = { 0.02, 0.05, 0.1, 0.125, 0.25, 0.33, 0.5, 0.75, 1, 1.5, 2, 3, 4, 6, 8, 12, 16, 25 }

-- the reference editor shows its pixel grid above 400 % and fades it in up to 550 %.
M.GRID_FROM, M.GRID_FULL = 4, 5.5
-- A drag shorter than this (screen points) on the zoom tool is a click.
M.REGION_SLOP = 4

-- The next zoom step past `z` in direction `dir` (1 in, -1 out), or z itself
-- at the end of the list.
function M.step(z: number, dir: number): number
	if dir > 0 then
		for _, s in M.STEPS do
			if s > z * 1.001 then
				return s
			end
		end
	else
		for i = #M.STEPS, 1, -1 do
			if M.STEPS[i] < z * 0.999 then
				return M.STEPS[i]
			end
		end
	end
	return z
end

-- The view that shows Canvas point (wx, wy) at screen (ax, ay) at `zoom`.
function M.anchored(v: any, zoom: number, ax: number, ay: number): (number, number, number)
	local wx, wy = (ax - v.x) / v.zoom, (ay - v.y) / v.zoom
	return ax - wx * zoom, ay - wy * zoom, zoom
end

-- The screen point that stays put going from view a to view b (both zooms
-- differ), so the eased wheel animation can carry any zoom move: zoom by
-- b.zoom / a.zoom about it. nil when the zooms are equal (a pure pan).
function M.fixed_point(a: any, b: any): (number?, number?)
	local dz = b.zoom - a.zoom
	if math.abs(dz) < 1e-12 * math.max(1, a.zoom) then
		return nil, nil
	end
	-- a.x + (p - a.x) * r = ... solve p = a.x + (p - a.x) * (b.zoom / a.zoom) + (b.x - a.x * r)
	local px = (b.x * a.zoom - a.x * b.zoom) / (a.zoom - b.zoom)
	local py = (b.y * a.zoom - a.y * b.zoom) / (a.zoom - b.zoom)
	return px, py
end

-- The view framing Canvas rect r = { x, y, w, h } in a w x h panel, centred,
-- as large as fits (zoom to region). `ins` = { l, t, r, b }: what the floating
-- panels cover, left out of the area (as zoom to selection does). A
-- degenerate rect keeps the zoom.
function M.region(r: { number }, sw: number, sh: number, lo: number, hi: number, cur: number, ins: any?): (number, number, number)
	local l, t = 0, 0
	local aw, ah = sw, sh
	if type(ins) == "table" then
		l, t = math.max(0, tonumber(ins.l) or 0), math.max(0, tonumber(ins.t) or 0)
		aw = sw - l - math.max(0, tonumber(ins.r) or 0)
		ah = sh - t - math.max(0, tonumber(ins.b) or 0)
		if aw < 40 or ah < 40 then -- panels over nearly all of it: the whole panel
			l, t, aw, ah = 0, 0, sw, sh
		end
	end
	local zoom = cur
	if r[3] > 0 and r[4] > 0 and aw > 0 and ah > 0 then
		zoom = math.clamp(math.min(aw / r[3], ah / r[4]), lo, hi)
	end
	return l + aw / 2 - (r[1] + r[3] / 2) * zoom, t + ah / 2 - (r[2] + r[4] / 2) * zoom, zoom
end

-- The first fit waits for a real size: a layout pass can report a sliver
-- (a few points high) before the panel settles, and a fit to it would
-- leave the board a speck.
M.FIT_MIN = 64

-- Whether the first sight frames the whole board under the panels (as
-- Shift+1) rather than within what they leave uncovered: only when that
-- area is too small to show it (a narrow tab with Properties open).
function M.first_whole(s: { w: number, h: number }, ins: any?): boolean
	if type(ins) ~= "table" then
		return true
	end
	local aw = s.w - math.max(0, tonumber(ins.l) or 0) - math.max(0, tonumber(ins.r) or 0)
	local ah = s.h - math.max(0, tonumber(ins.t) or 0) - math.max(0, tonumber(ins.b) or 0)
	return aw < 240 or ah < 160
end

local function meets(r: { number }, v: any, s: { w: number, h: number }): boolean
	local x0, y0 = r[1] * v.zoom + v.x, r[2] * v.zoom + v.y
	local x1, y1 = x0 + r[3] * v.zoom, y0 + r[4] * v.zoom
	return x1 > 0 and y1 > 0 and x0 < s.w and y0 < s.h
end
M.meets = meets

-- How much of content that was in view stays in view after a sharp shrink:
-- a strip this wide (or all of it, when smaller), enough to find and grab.
M.KEEP_STRIP = 48

-- The area of a w x h Canvas the floating panels leave uncovered (`ins` =
-- { l, t, r, b }), as screen x0, y0, x1, y1; the whole Canvas when they
-- leave under 40 points either way (nothing can show there).
function M.free_rect(s: { w: number, h: number }, ins: any?): (number, number, number, number)
	if type(ins) ~= "table" then
		return 0, 0, s.w, s.h
	end
	local l, t = math.max(0, tonumber(ins.l) or 0), math.max(0, tonumber(ins.t) or 0)
	local r, b = math.max(0, tonumber(ins.r) or 0), math.max(0, tonumber(ins.b) or 0)
	if s.w - l - r < 40 or s.h - t - b < 40 then
		return 0, 0, s.w, s.h
	end
	return l, t, s.w - r, s.h - b
end

-- The content as boxes ({ x, y, w, h }, board points): a list of them (each
-- object on its own, so the empty middle of a sparse board never counts as
-- content shown), or one box.
local function boxes_of(ext: any): { { number } }
	if type(ext) ~= "table" then
		return {}
	end
	if type(ext[1]) == "number" then
		return { ext }
	end
	return ext
end

-- One axis of one box: the shift that leaves `need` of [a0, a1] inside
-- [f0, f1] (0 when it already does).
local function shift_in(a0: number, a1: number, f0: number, f1: number, need: number): number
	if math.min(a1, f1) - math.max(a0, f0) >= need then
		return 0
	elseif a1 < f0 + need then
		return f0 + need - a1
	end
	return (f1 - need) - a0
end

-- The least of a box that counts as shown beside the panels: a piece to
-- find and grab.
M.REACH_MIN = 24

local function span(b: { number }, v: any): (number, number, number, number)
	local z = v.zoom
	local x0, y0 = b[1] * z + v.x, b[2] * z + v.y
	return x0, y0, x0 + b[3] * z, y0 + b[4] * z
end

-- The view moved as little as it takes for one of `boxes` to show a strip
-- (KEEP_STRIP, or all of it when smaller) in the uncovered area; the view as
-- it is when one already does. `wants` (optional, per box: { x, y } screen
-- points it showed before) lowers a box's strip to what it showed, though
-- never under REACH_MIN, and a box with no entry there is not brought in.
function M.reach(v: any, ext: any, s: { w: number, h: number }, ins: any?, wants: { any }?): (number, number)
	local boxes = boxes_of(ext)
	local fx0, fy0, fx1, fy1 = M.free_rect(s, ins)
	local best, bx, by = math.huge, 0, 0
	for i, b in boxes do
		local want = if wants then wants[i] else nil
		if b[3] >= 0 and b[4] >= 0 and (wants == nil or want ~= nil) then
			local x0, y0, x1, y1 = span(b, v)
			-- (a point still lands inside: overlaps are measured strictly)
			local nx = math.min(M.KEEP_STRIP, math.max(x1 - x0, 1), fx1 - fx0)
			local ny = math.min(M.KEEP_STRIP, math.max(y1 - y0, 1), fy1 - fy0)
			-- still as much as it showed before: fine; else back to that,
			-- at least REACH_MIN (never past the full strip)
			local okx, oky = nx, ny
			if want then
				okx, oky = math.min(nx, want[1]), math.min(ny, want[2])
				nx = math.min(nx, math.max(want[1], M.REACH_MIN))
				ny = math.min(ny, math.max(want[2], M.REACH_MIN))
			end
			if shift_in(x0, x1, fx0, fx1, okx) == 0 and shift_in(y0, y1, fy0, fy1, oky) == 0 then
				return v.x, v.y
			end
			local dx, dy = shift_in(x0, x1, fx0, fx1, nx), shift_in(y0, y1, fy0, fy1, ny)
			local cost = math.abs(dx) + math.abs(dy)
			if cost < best then
				best, bx, by = cost, dx, dy
			end
		end
	end
	if best == math.huge then
		return v.x, v.y
	end
	return v.x + bx, v.y + by
end

-- What each box shows of itself in the uncovered area ({ x, y } screen
-- points), nil for a box that shows nothing there.
local function showing(v: any, boxes: { { number } }, s: { w: number, h: number }, ins: any?): ({ any }, boolean)
	local fx0, fy0, fx1, fy1 = M.free_rect(s, ins)
	local out, any = {}, false
	for i, b in boxes do
		local x0, y0, x1, y1 = span(b, v)
		local ox = math.min(x1, fx1) - math.max(x0, fx0)
		local oy = math.min(y1, fy1) - math.max(y0, fy0)
		-- (a point inside shows: its overlap is 0 but it is within)
		if (ox > 0 or (ox == 0 and x0 > fx0 and x0 < fx1)) and (oy > 0 or (oy == 0 and y0 > fy0 and y0 < fy1)) then
			out[i] = { ox, oy }
			any = true
		end
	end
	return out, any
end

-- Whether any of the boxes shows in the uncovered area of a w x h Canvas.
function M.shows(v: any, ext: any, s: { w: number, h: number }, ins: any?): boolean
	local _, any = showing(v, boxes_of(ext), s, ins)
	return any
end

-- Where a view the person chose (or a restored one) goes when the Canvas
-- changes size from `old` to `new`: it stays put (the board keeps its place
-- on screen, as in the file format and Figma), so growth past an edge the host clips
-- never carries the board out of sight. Only when no object that showed in
-- the uncovered area (`ins`, the panels now) still shows as much of itself
-- there (up to a KEEP_STRIP, at least REACH_MIN) does the view move, by as
-- little as brings the nearest of them back (`reach`). Objects that didn't
-- show there (panned away, or under a panel) are left alone. `ext`: the
-- objects' boxes, or one box.
-- One pass (it runs on every size change, on documents of thousands of
-- roots): it stops at the first object that showed and still shows enough,
-- and hands only the objects that showed to `reach`.
function M.resized(v: any, old: { w: number, h: number }, new: { w: number, h: number }, ext: any, ins: any?): (number, number)
	local boxes = boxes_of(ext)
	local ox0, oy0, ox1, oy1 = M.free_rect(old, ins)
	local fx0, fy0, fx1, fy1 = M.free_rect(new, ins)
	local shown, wants = nil, nil
	for _, b in boxes do
		local x0, y0, x1, y1 = span(b, v)
		local ox = math.min(x1, ox1) - math.max(x0, ox0)
		local oy = math.min(y1, oy1) - math.max(y0, oy0)
		-- (as `showing`: a point inside shows)
		if (ox > 0 or (ox == 0 and x0 > ox0 and x0 < ox1)) and (oy > 0 or (oy == 0 and y0 > oy0 and y0 < oy1)) then
			if b[3] >= 0 and b[4] >= 0 then
				-- (as `reach`: still as much as it showed, up to the strip)
				local okx = math.min(M.KEEP_STRIP, math.max(x1 - x0, 1), fx1 - fx0, ox)
				local oky = math.min(M.KEEP_STRIP, math.max(y1 - y0, 1), fy1 - fy0, oy)
				if shift_in(x0, x1, fx0, fx1, okx) == 0 and shift_in(y0, y1, fy0, fy1, oky) == 0 then
					return v.x, v.y
				end
			end
			shown = shown or {}
			wants = wants or {}
			table.insert(shown, b)
			table.insert(wants, { ox, oy })
		end
	end
	if not shown then
		return v.x, v.y
	end
	return M.reach(v, shown, new, ins, wants)
end

-- Whether an untouched automatic view fits again on a size change from `old`
-- to `new` (each at least FIT_MIN): on a shrink, and on growth back within
-- `home`, the size of the first sight's fit (space a panel or a narrow tab
-- took has returned). Growth past `home` (a maximised window, or the editor
-- stretched past a clipped edge for a layout pass) keeps the view, so it is
-- never centred in space that isn't shown.
function M.refits(old: { w: number, h: number }, new: { w: number, h: number }, home: any): boolean
	if new.w < M.FIT_MIN or new.h < M.FIT_MIN then
		return false
	end
	if new.w < old.w or new.h < old.h then
		return home == nil or new.h <= home.h + 0.5 or new.h <= old.h
	end
	return home ~= nil and new.w <= home.w + 0.5 and new.h <= home.h + 0.5
end

-- Whether `v` is still the automatic view `auto` (numbers, as the host may
-- hand state back as a copy).
function M.same_view(v: any, auto: any): boolean
	return v ~= nil and auto ~= nil and math.abs(v.x - auto.x) < 1e-6 and math.abs(v.y - auto.y) < 1e-6
		and math.abs(v.zoom - auto.zoom) < 1e-9
end

-- What a wheel event does, per the format's input handler:
--   Ctrl (a trackpad pinch on most hosts): zoom, never inverted;
--   Meta, or any wheel with "Use scroll wheel to zoom": zoom, inverted with
--   "Invert zoom direction"; Shift then still pans sideways;
--   otherwise pan, Shift sideways when the device sent no dx.
-- Returns ("zoom", factor) or ("pan", dx, dy) in screen points.
function M.wheel_action(e: any, prefs: { wheel_zoom: boolean, invert_zoom: boolean }): (string, number, number?)
	local dx, dy = e.dx or 0, e.dy or 0
	if e.ctrl then
		return "zoom", math.clamp(math.exp(-dy * 0.01), 0.5, 2), nil
	end
	if e.meta or (prefs.wheel_zoom and not e.shift) then
		local d = if dy ~= 0 then dy else dx
		local sign = if prefs.invert_zoom then -1 else 1
		return "zoom", math.clamp(math.exp(-d * 0.01 * sign), 0.5, 2), nil
	end
	if e.shift and dx == 0 then
		dx, dy = dy, 0
	end
	return "pan", -dx, -dy
end

local function hundredth(v: number): number
	return math.floor(v * 100 + 0.5) / 100
end
M.hundredth = hundredth

local function round(v: number): number
	return math.floor(v + 0.5)
end

-- A coordinate or size as stored: whole points with pixel snapping, else
-- hundredths (no float noise from screen-to-Canvas division).
function M.px(v: number, snap: boolean): number
	return if snap then round(v) else hundredth(v)
end

-- A move's delta: with pixel snapping the moved box's top-left lands on
-- whole points (the selection keeps its inner offsets); without it the raw
-- delta in hundredths.
function M.move_delta(dx: number, dy: number, from: { number }, snap: boolean): (number, number)
	if not snap then
		return hundredth(dx), hundredth(dy)
	end
	return round(from[1] + dx) - from[1], round(from[2] + dy) - from[2]
end

-- A drawn rectangle from origin (x0, y0) and signed size (w, h).
function M.draw_rect(x0: number, y0: number, w: number, h: number, snap: boolean): { number }
	local ax, ay = math.min(x0, x0 + w), math.min(y0, y0 + h)
	local bx, by = math.max(x0, x0 + w), math.max(y0, y0 + h)
	if snap then
		ax, ay, bx, by = round(ax), round(ay), round(bx), round(by)
	else
		ax, ay, bx, by = hundredth(ax), hundredth(ay), hundredth(bx), hundredth(by)
	end
	return { ax, ay, bx - ax, by - ay }
end

-- A drawn line's end points. With pixel snapping they land on pixel centres
-- (half points), so a 1 point centred stroke covers whole pixels instead of
-- straddling two; that is the "half-pixel" rule. Without it, hundredths.
function M.draw_line(x0: number, y0: number, x1: number, y1: number, snap: boolean): { number }
	if snap then
		local function c(v: number): number
			return math.floor(v) + 0.5
		end
		return { c(x0), c(y0), c(x1), c(y1) }
	end
	return { hundredth(x0), hundredth(y0), hundredth(x1), hundredth(y1) }
end

local function num(v: number): string
	local r = hundredth(v)
	if r == math.floor(r) then
		return tostring(math.floor(r))
	end
	return tostring(r)
end
M.num = num

-- A line node's box and path for end points l = { x0, y0, x1, y1 }: the box
-- spans whole points around them (at least 1 x 1) and the path keeps the
-- half points relative to it. Returns x, y, w, h, geometry.
function M.line_box(l: { number }, snap: boolean): (number, number, number, number, string)
	local x0, y0 = math.min(l[1], l[3]), math.min(l[2], l[4])
	local x1, y1 = math.max(l[1], l[3]), math.max(l[2], l[4])
	local bx, by, bw, bh
	if snap then
		bx, by = math.floor(x0), math.floor(y0)
		bw, bh = math.max(1, math.ceil(x1) - bx), math.max(1, math.ceil(y1) - by)
	else
		bx, by = hundredth(x0), hundredth(y0)
		bw, bh = math.max(1, hundredth(x1 - x0)), math.max(1, hundredth(y1 - y0))
	end
	local geometry = `M{num(l[1] - bx)} {num(l[2] - by)} L{num(l[3] - bx)} {num(l[4] - by)}`
	return bx, by, bw, bh, geometry
end

-- How strongly the pixel grid shows at `zoom` (0 hidden .. 1 full).
function M.grid_alpha(zoom: number): number
	if zoom <= M.GRID_FROM then
		return 0
	end
	return math.clamp((zoom - M.GRID_FROM) / (M.GRID_FULL - M.GRID_FROM), 0, 1)
end

-- The pixel grid's lines in a w x h panel: screen positions of whole Canvas
-- points, each on a device pixel's centre (crisp 1 point lines that keep
-- their place while the view is still). Returns xs, ys.
function M.grid_lines(v: any, w: number, h: number): ({ number }, { number })
	local xs, ys = {}, {}
	if v.zoom <= M.GRID_FROM or w <= 0 or h <= 0 then
		return xs, ys
	end
	local x0 = math.ceil((0 - v.x) / v.zoom)
	local x1 = math.floor((w - v.x) / v.zoom)
	local y0 = math.ceil((0 - v.y) / v.zoom)
	local y1 = math.floor((h - v.y) / v.zoom)
	-- (bounded: 4 points apart at least, so a 4K panel has under 1000 lines each way)
	for k = x0, x1 do
		table.insert(xs, math.floor(v.x + k * v.zoom) + 0.5)
	end
	for k = y0, y1 do
		table.insert(ys, math.floor(v.y + k * v.zoom) + 0.5)
	end
	return xs, ys
end

-- The pixel grid's segments over content only, as the reference editor draws it (its shader
-- skips transparent pixels): `boxes` are Canvas rects { x, y, w, h } (the
-- top-level layers' bounds); each line is cut to the boxes it crosses, and
-- the empty canvas around them stays clear. Returns a flat list
-- x1, y1, x2, y2, ... in panel points.
function M.grid_segments(v: any, w: number, h: number, boxes: { any }): { number }
	local out = {}
	local xs, ys = M.grid_lines(v, w, h)
	if #xs == 0 and #ys == 0 then
		return out
	end
	for _, b in boxes do
		local bx0 = math.max(0, v.x + b[1] * v.zoom)
		local by0 = math.max(0, v.y + b[2] * v.zoom)
		local bx1 = math.min(w, v.x + (b[1] + b[3]) * v.zoom)
		local by1 = math.min(h, v.y + (b[2] + b[4]) * v.zoom)
		if bx1 > bx0 and by1 > by0 then
			for _, x in xs do
				if x > bx0 and x < bx1 then
					table.insert(out, x)
					table.insert(out, by0)
					table.insert(out, x)
					table.insert(out, by1)
				end
			end
			for _, y in ys do
				if y > by0 and y < by1 then
					table.insert(out, bx0)
					table.insert(out, y)
					table.insert(out, bx1)
					table.insert(out, y)
				end
			end
		end
	end
	return out
end

-- Model.snap_box without equal-spacing candidates: edges and centres of
-- the targets and the parent only.
function M.snap_edges(Model: any, m: { number }, t: any, thr: number, no_x: boolean?, no_y: boolean?): (number, number)
	local lx, ly = {}, {}
	local all = table.clone(t.boxes)
	if t.parent then
		table.insert(all, t.parent)
	end
	for _, b in all do
		for _, v in Model.xs_of(b) do
			table.insert(lx, v)
		end
		for _, v in Model.ys_of(b) do
			table.insert(ly, v)
		end
	end
	local dx = if no_x then nil else Model.snap1(Model.xs_of(m), lx, thr)
	local dy = if no_y then nil else Model.snap1(Model.ys_of(m), ly, thr)
	return dx or 0, dy or 0
end

return M
