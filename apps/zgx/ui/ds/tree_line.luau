local M = {}

M.TREE = { loader = 16, trunk = 8.5, bend = 6, tip = 20, glyph_left = 24, glyph = 16, gutter = 48, row = 28, header = 26 }

local HALF = 0.5

export type Branch = { x: number, mid: number, tip: number, h: number, bend: number, on: boolean }

function M.branch(b: Branch): any
	local x, mid, tip, h, bend = b.x, b.mid, b.tip, b.h, b.bend
	local path = ui.path():move(x - HALF, 0)
	if b.on then
		local t = 1 - math.sqrt(2 * HALF / (bend + HALF))
		local cx, cy = x + bend + (x - HALF - (x + bend)) * t, mid + HALF
		local y2 = mid + HALF + (mid - bend - (mid + HALF)) * t * t
		path = path:line(x - HALF, h):line(x + HALF, h):line(x + HALF, y2):quad(cx, cy, x + bend, mid + HALF)
	else
		path = path:line(x - HALF, mid - bend):quad(x - HALF, mid + HALF, x + bend, mid + HALF)
	end
	return path:line(tip, mid + HALF)
		:line(tip, mid - HALF)
		:line(x + bend, mid - HALF)
		:quad(x + HALF, mid - HALF, x + HALF, mid - bend)
		:line(x + HALF, 0)
		:close()
end

function M.trunk(x: number, h: number): any
	return ui.path():move(x - HALF, 0):line(x - HALF, h):line(x + HALF, h):line(x + HALF, 0):close()
end

return M
