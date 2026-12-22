--!nonstrict
-- Driver for imgedit_native_test.py: the Luau half of the native path.
--   luau imgedit_native_driver.luau -a W H PARAMS_LUAU
-- grid.luau next to it holds `return { w, h, r, g, b, a }` (a zeron.image
-- grid); prints `OK <coverage> <seconds>` then the mask as JSON (imgops.wire).
-- (standalone luau has no io: the runner copies this driver beside the grid)
local O = require("../overlay/engine/imgops")
local w, h, ptext = ...
local gr = require("./grid")
local params = loadstring("return " .. (ptext or "{}"))()

local function json(v: any): string
	local t = type(v)
	if t == "number" then
		if v ~= v or v == math.huge or v == -math.huge then
			return "0"
		end
		return if v == math.floor(v) and math.abs(v) < 1e15 then string.format("%d", v) else string.format("%.5g", v)
	elseif t == "boolean" then
		return tostring(v)
	elseif t == "string" then
		return '"' .. v:gsub('[%c"\\]', function(c)
			return string.format("\\u%04x", string.byte(c))
		end) .. '"'
	elseif t == "table" then
		if #v > 0 or next(v) == nil then
			local parts = table.create(#v)
			for i, x in v do
				parts[i] = json(x)
			end
			return "[" .. table.concat(parts, ",") .. "]"
		end
		local parts = {}
		for k, x in v do
			table.insert(parts, json(tostring(k)) .. ":" .. json(x))
		end
		return "{" .. table.concat(parts, ",") .. "}"
	end
	return "null"
end

local t0 = os.clock()
local mask = O.mask({ w = tonumber(w), h = tonumber(h) }, params, gr)
print("OK", mask.coverage, string.format("%.3f", os.clock() - t0))
print(json(O.wire(mask)))
