--!nonstrict
-- Driver for imgcodec_test.py: luau imgcodec_driver.luau -a MODE BASE64 [MAXPIXELS]
local C = require("../overlay/engine/imgcodec")
local mode, b64, cap = ...
if cap then C.MAX_PIXELS = tonumber(cap) end
local ok, err = pcall(function()
	local bytes = C.decode64(b64)
	local t0 = os.clock()
	local img = C.decode(bytes)
	local t1 = os.clock()
	if mode == "decode" then
		print(img.w, img.h, img.scale, string.format("%.3f", t1 - t0))
		print(C.encode64(table.concat(img.rows)))
	elseif mode == "png" then
		local png = C.encode_png(img)
		print(img.w, img.h, img.scale, string.format("%.3f", os.clock() - t1))
		print(C.encode64(png))
	end
end)
if not ok then print("ERROR", C.message(err)) end
