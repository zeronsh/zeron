--!nonstrict
-- Driver for imgops_test.py: luau imgops_driver.luau -a MODE BASE64 PARAMS_LUAU [BG_BASE64]
local C = require("../overlay/engine/imgcodec")
local O = require("../overlay/engine/imgops")
local mode, b64, ptext, bg64 = ...
local params = loadstring("return " .. (ptext or "{}"))()
local ok, err = pcall(function()
	local img = C.decode(C.decode64(b64))
	local t0 = os.clock()
	if mode == "cutout" then
		local out, mask = O.cutout(img, params)
		print("OK", string.format("%.3f", os.clock() - t0), mask.coverage, #mask.models, mask.transparent and "clear" or "opaque")
		print(C.encode64(C.encode_png(out)))
	elseif mode == "replace" then
		local mask = O.mask(img, params)
		local bg = if bg64 then O.cover(C.decode(C.decode64(bg64)), img.w, img.h) else O.solid(img.w, img.h, params.color or "#00ff00")
		local out = O.composite(img, mask, bg)
		print("OK", string.format("%.3f", os.clock() - t0))
		print(C.encode64(C.encode_png(out)))
	elseif mode == "trace" then
		local r = O.trace(img, params)
		print("OK", string.format("%.3f", os.clock() - t0), #r.layers, r.points, r.dropped)
		print(C.encode64(r.svg))
	end
end)
if not ok then print("ERROR", C.message(err)) end
