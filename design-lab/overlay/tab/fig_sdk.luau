--!nocheck
-- Lane 21: the plugin SDK for the Figma window code. The tab has no global
-- `zeron`: the plugin's module is require("../zeron")("design-lab"), as in
-- tab/lab.luau. Calls pass options (timeouts) through to the service, which
-- Guard.service would drop, and run their callbacks protected.
local M = {}

-- Tests set M.lib to a fake module; false once binding failed (outside Zeron).
M.lib = nil :: any

function M.zeron(): any?
	if M.lib == nil then
		local ok, z = pcall(function()
			return require("../zeron")("design-lab")
		end)
		M.lib = if ok and type(z) == "table" then z else false
	end
	return M.lib or nil
end

local function protect(where: string, f: any): any
	if type(f) ~= "function" then
		return function() end
	end
	return function(...)
		local ok, err = pcall(f, ...)
		if not ok then
			print(`Design Lab Figma {where}: {tostring(err)}`)
		end
	end
end

-- service:call(name, args, opts) with ok(result) / bad(message); bad gets a
-- message, never an error thrown into the window, when Zeron isn't there.
function M.call(name: string, args: any, opts: any?, ok: any?, bad: any?)
	local fail = protect(name .. " failure", bad)
	local z = M.zeron()
	local okS, s = pcall(function()
		return z and z.service()
	end)
	if not okS or s == nil then
		fail("the Design Lab service isn't available")
		return
	end
	local okC, promise = pcall(function()
		return s:call(name, args, opts)
	end)
	if not okC or type(promise) ~= "table" then
		fail(if okC then "no answer" else tostring(promise))
		return
	end
	promise:after(protect(name .. " answer", ok), fail)
end

-- The panel context (the window's session), nil outside Zeron.
function M.context(name: string): any?
	local z = M.zeron()
	local ok, v = pcall(function()
		return z and z.context(name)
	end)
	return if ok then v else nil
end

return M
