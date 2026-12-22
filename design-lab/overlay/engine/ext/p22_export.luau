--!nonstrict
-- Lane 22 service calls (reports/export.md): vector export jobs for the
-- editor window and saved export settings. Agents reach the same core
-- through engine/vx_delivery.luau `export(args)` (lane 25's design_export).
local Delivery = require("../vx_delivery")

local PREF_KEYS = {
	format = "string", scale = "number", quality = "number", scope = "string", outline = "boolean",
	tiles = "boolean", partial = "boolean",
}

local function clean_prefs(p: any): any
	local out = {}
	if type(p) ~= "table" then
		return out
	end
	for k, t in PREF_KEYS do
		if type(p[k]) == t then
			out[k] = p[k]
		end
	end
	if out.scale then
		out.scale = math.clamp(out.scale, 0.1, 8)
	end
	if out.quality then
		out.quality = math.clamp(math.floor(out.quality), 1, 100)
	end
	return out
end

return {
	id = "22-export",
	install = function(env: any)
		Delivery.bind(env)
		local function did_ok(args: any)
			if type(args) ~= "table" or type(args.did) ~= "string" then
				error("bad_params: needs a did", 0)
			end
			env.held(args.did)
		end
		env.serve("vx_export", function(args: any)
			did_ok(args)
			return Delivery.start(args)
		end)
		-- headless (no window): vector files only, pieces refused unless partial
		env.serve("vx_headless", function(args: any)
			did_ok(args)
			return Delivery.export(args)
		end)
		-- (ticket calls carry no did: they don't hold the design's lock)
		env.serve("vx_piece", function(args: any)
			return Delivery.piece(args)
		end)
		env.serve("vx_finish", function(args: any)
			return Delivery.finish(args)
		end)
		env.serve("vx_part", function(args: any)
			return Delivery.part(args)
		end)
		env.serve("vx_cancel", function(args: any)
			return Delivery.cancel(args)
		end)
		env.serve("vx_prefs", function(args: any)
			did_ok(args)
			local Designs = require("../designs")
			local key = "vx:" .. args.did
			if args.prefs ~= nil then
				local merged = clean_prefs(Designs.kv_get(key))
				for k, v in clean_prefs(args.prefs) do
					merged[k] = v
				end
				Designs.kv_set(key, merged)
				return merged
			end
			return clean_prefs(Designs.kv_get(key))
		end)
	end,
}
