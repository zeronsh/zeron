--!nonstrict
local SavedNames = require("../saved_names")
-- Lane 16 service side: script nodes' runtime bound to the service, and the
-- design_asset agent tool (version-checked project text assets).
local Code = require("../code_node")
local Assets = require("../code_assets")
local Designs = require("../designs")

local ACTIONS = "list, read, write, edit or version"

local function decode_edits(z, edits)
	if type(edits) == "string" then
		local ok, v = pcall(z.json.decode, edits)
		if not ok or type(v) ~= "table" then
			error("edits is a JSON list of {find, replace, all?}", 0)
		end
		return v
	end
	return edits
end

return {
	id = "16-code",
	install = function(env)
		local z = env.zeron
		Code.bind(z)
		-- Draws the script nodes that run `path`, as one step.
		local function redraw(did, path, by, chat)
			local d = env.held(did)
			if #Code.users(d.doc, path) == 0 then return nil end
			return env.exclusive(did, function()
				local c = Designs.commit(d, "Edit " .. path, by, chat)
				env.tell_changed(d, c, by, "Edit " .. path, chat)
				return d.version
			end)
		end
		local function asset(args, call)
			assert(type(args) == "table" and type(args.did) == "string", "Give did")
			local did = args.did
			assert(Designs.exists(did), "Design not found")
			local action = args.action or (if args.text ~= nil then "write" elseif args.edits ~= nil then "edit" elseif args.path ~= nil then "read" else "list")
			local chat = call and call.chat
			local ok, r = pcall(function()
				if action == "list" then
					return { did = did, assets = Assets.list(did) }
				elseif action == "read" then
					local text, v = Assets.read(did, args.path)
					local users = if string.sub(args.path, 1, 9) == SavedNames.ASSET_SCHEME then nil else Code.users(env.held(did).doc, (Assets.check_path(args.path)))
					return { path = args.path, version = v, text = text, usedBy = users }
				elseif action == "version" then
					return { path = args.path, version = Assets.version(did, args.path) }
				elseif action == "write" then
					local held = require("../code_agent").held_paths(env.held(did).doc)
					local v, p = Assets.write(did, args.path, args.text, args.expectedVersion, "agent", held)
					return { path = p, version = v, designVersion = redraw(did, p, "agent", chat) }
				elseif action == "edit" then
					local held = require("../code_agent").held_paths(env.held(did).doc)
					local v, n = Assets.edit(did, args.path, decode_edits(z, args.edits), args.expectedVersion, "agent", held)
					local p = Assets.check_path(args.path)
					return { path = p, version = v, replaced = n, designVersion = redraw(did, p, "agent", chat) }
				end
				error("Expected action " .. ACTIONS, 0)
			end)
			if ok then return r end
			local out = { error = Assets.message(r) }
			if type(r) == "table" then
				out.conflict = r.conflict
				out.version = r.version
			end
			return out
		end
		z.tool({ name = "design_asset", run = asset })
		-- The window's source editor and asset list.
		env.serve("code_assets", function(args)
			return asset(args, nil)
		end)
	end,
}
