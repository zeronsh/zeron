--!nonstrict
-- Lane 26 service calls: `pen_check` (dependency graph and loss report of
-- the export a format would write) and `pen_repair` (relink, accept,
-- unaccept, undo), plus the agent tool `design_pen_check`.
local Check = require("../pen_check")

local function format_of(v: any): string
	return if v == "pen" then "pen" else "pen-project"
end

return {
	id = "26-pen-fidelity",
	install = function(env)
		local z = env.zeron
		local Library = require("../library")
		-- undo and redo of a reload bring its motion back
		Check.install(z, env.emit)

		local function run_check(d: any, format: string): any
			local result = Library.export(d, format)
			local check = (type(result) == "table" and result.check) or { deps = {}, summary = { total = 0, ok = 0, warn = 0, error = 0, blocking = {} },
				report = { status = "unknown", edits = 0, losses = {}, lines = {} }, blocking = 0 }
			check.name = d.name
			check.format = format
			check.undo = Check.undo_depth(z, d.did)
			check.warnings = result and result.warnings or {}
			return check
		end

		local function pictures_changed(d: any)
			local all = {}
			for _, n in d.doc.children do
				if type(n) == "table" and n.id then
					all[n.id] = (d.rootv and d.rootv[n.id]) or 0
				end
			end
			env.emit("changed", { did = d.did, version = d.version, roots = all, by = "images", label = "Images", refetch = true })
		end

		local function repair(d: any, args: any): any
			local out = Check.repair(z, d, args)
			if out.images then
				pictures_changed(d)
			end
			env.emit("pen_check", { did = d.did })
			out.check = run_check(d, format_of(args.format))
			return out
		end

		env.serve("pen_check", function(args)
			return run_check(env.held(args.did), format_of(args.format))
		end)

		env.serve("pen_repair", function(args)
			return repair(env.held(args.did), args)
		end)

		z.tool({ name = "design_pen_check", run = function(args)
			if type(args) ~= "table" or type(args.did) ~= "string" then
				return { error = "Pass did" }
			end
			local action = args.action or "check"
			local ok, res = pcall(env.exclusive, args.did, function()
				local d = env.held(args.did)
				if action == "check" then
					return run_check(d, format_of(args.format))
				end
				if action == "relink" and type(args.base64) == "string" then
					local img = require("../images").put(args.base64)
					args.key = img.key
				end
				return repair(d, args)
			end)
			if not ok then
				return { error = (tostring(res):gsub("^bad_params: ", "")) }
			end
			return res
		end })
	end,
}
