--!nonstrict
-- Timing for local image editing on a synthetic photo: luau design-lab/tests/imgedit_bench.luau -a [W H]
local C = require("../overlay/engine/imgcodec")
local O = require("../overlay/engine/imgops")
local W, H = ...
W, H = tonumber(W) or 1600, tonumber(H) or 1200
local rows = {}
local t = {}
for y = 0, H - 1 do
	for x = 0, W - 1 do
		local dx, dy = x - W / 2, y - H / 2
		local inside = dx * dx / (W * W * 0.09) + dy * dy / (H * H * 0.09) < 1
		local o = x * 4
		if inside then
			t[o + 1], t[o + 2], t[o + 3] = 180 + (x * 7 + y * 3) % 60, 40 + (x * y) % 50, 30
		else
			t[o + 1], t[o + 2], t[o + 3] = 225 - y * 20 // H + (x * 13 + y * 7) % 7, 222 - y * 20 // H, 215
		end
		t[o + 4] = 255
	end
	rows[y + 1] = C.str(t, 1, W * 4)
end
local img = { w = W, h = H, rows = rows }
local clock = os.clock
local t0 = clock()
local png = C.encode_png(img)
local t1 = clock()
local back = C.decode_png(png)
local t2 = clock()
local out, mask = O.cutout(back, {})
local t3 = clock()
local png2 = C.encode_png(out)
local t4 = clock()
local tr = O.trace(back, { colors = 6, detail = 6 })
local t5 = clock()
print(string.format("%dx%d encode %.2fs (%d KB) decode %.2fs cutout %.2fs (cover %.2f) encode-cut %.2fs (%d KB) trace %.2fs (%d layers, %d pts)",
	W, H, t1 - t0, #png // 1024, t2 - t1, t3 - t2, mask.coverage, t4 - t3, #png2 // 1024, t5 - t4, #tr.layers, tr.points))
