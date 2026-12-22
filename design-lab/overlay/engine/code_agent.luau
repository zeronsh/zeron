--!nonstrict
-- design_execute's script-node and asset calls (the format's names):
--   ReadAsset(path) -> text                 a design asset or a bundled links goodie
--   WriteAsset(path, text, opts?) -> version   opts.expectedVersion: fail on a newer file
--   EditAsset(path, edits, opts?) -> version   edits = { {find, replace, all?} }
--   AssetVersion(path) -> number?           nil when the file doesn't exist
--   ListAssets() -> { {path, version, size} }
--   Insert(parent, { type = "script", scriptUri, inputs, width, height, … })
--   InsertScript(parent, { uri, inputs?, width?, height?, x?, y?, name?, source? }) -> id
--   SetInputs(id, inputs, opts?)            merge (opts.replace: replace); null unsets
--   Script(id) -> { uri, lang, inputs, params, error, ran, history }
--   Rerun(id)                               draw again at the end of the call
--                                           (refused for an imported, held program)
--   ConvertToLayers(id) -> id               the layers as an editable frame
-- Snippets run inside zeron.eval, where nothing may wait on the database:
-- these calls work on a snapshot of the design's files loaded before the
-- snippet (Assets.snapshot), saved just before the call commits
-- (Assets.flush, patched into Agent.execute) and dropped when it fails. An
-- agent's own new text is approved; a copy or edit of a program nobody
-- approved, or a write into a file a held node runs, stays held for the
-- person (code_assets). Script nodes draw when the call commits.
local Code = require("./code_node")
local Assets = require("./code_assets")
local U = require("./util")

local M = {}

local function message(err)
	return Assets.message(err)
end

-- The files held nodes run (an agent's write there approves nothing).
local function held_paths(doc)
	local out = {}
	Code.walk(doc, function(n)
		if n.code.held and type(n.code.uri) == "string" then out[n.code.uri] = true end
	end)
	return out
end
M.held_paths = held_paths

function M.install(env, api, draft, made, id_of)
	local did = draft.d.did
	local snap = Assets.snapshot(did, held_paths(draft.d.doc))
	draft.code_snapshot = snap
	local function opt_version(opts)
		if type(opts) == "table" then return opts.expectedVersion end
		if type(opts) == "number" then return opts end
		return nil
	end
	local function call(f, ...)
		local r = table.pack(pcall(f, ...))
		if not r[1] then error(message(r[2]), 0) end
		return table.unpack(r, 2, r.n)
	end
	env.ReadAsset = api("ReadAsset", function(path)
		return (call(Assets.read, snap, path))
	end)
	env.WriteAsset = api("WriteAsset", function(path, text, opts)
		return (call(Assets.write, snap, path, text, opt_version(opts), "agent"))
	end)
	env.EditAsset = api("EditAsset", function(path, edits, opts)
		return (call(Assets.edit, snap, path, edits, opt_version(opts), "agent"))
	end)
	env.AssetVersion = api("AssetVersion", function(path)
		return Assets.version(snap, path)
	end)
	env.ListAssets = api("ListAssets", function()
		return Assets.list(snap)
	end)

	-- the format's script nodes in Insert, at any depth of what is inserted.
	local function convert(node, depth)
		if type(node) ~= "table" or depth > 48 then return node end
		if node.type == "script" then
			local p, why = Assets.check_path(node.scriptUri)
			if not p then error("script node: " .. why, 0) end
			local out = Code.from_design_file(node, node.id)
			out.code.uri = p
			if node.inProgress ~= nil then out.inProgress = node.inProgress end
			return out
		end
		if type(node.children) == "table" then
			for i, c in node.children do
				node.children[i] = convert(c, depth + 1)
			end
		end
		return node
	end
	local insert = env.Insert
	env.Insert = function(parent, node, ...)
		if node == nil and type(parent) == "table" then
			return insert(convert(parent, 0), nil, ...)
		end
		return insert(parent, convert(node, 0), ...)
	end
	env.InsertScript = api("InsertScript", function(parent, o)
		if o == nil and type(parent) == "table" then
			o, parent = parent, nil
		end
		if type(o) ~= "table" then error("InsertScript takes { uri, inputs, width, height }", 0) end
		local p, why = Assets.check_path(o.uri)
		if not p then error(why, 0) end
		if type(o.source) == "string" then
			if Assets.try_read(snap, p) ~= o.source then
				call(Assets.write, snap, p, o.source, opt_version(o), "agent")
			end
		elseif Assets.version(snap, p) == nil then
			error("No asset " .. p .. ": write it with WriteAsset first or pass source", 0)
		end
		local node = Code.new_node(nil, { uri = p, inputs = o.inputs, x = o.x, y = o.y, width = o.width, height = o.height, name = o.name or string.match(p, "([^/]+)%.%w+$") })
		return made(draft:insert(id_of(parent), node))
	end)
	local function script(id)
		local sid = id_of(id)
		local f = sid and draft:find(sid)
		if not f then error("No layer " .. tostring(sid), 0) end
		if type(f.node.code) ~= "table" then error("\"" .. tostring(f.node.name) .. "\" is not a script node", 0) end
		return f, sid
	end
	env.SetInputs = api("SetInputs", function(id, inputs, opts)
		local f, sid = script(id)
		if type(inputs) ~= "table" then error("inputs is a table", 0) end
		local c = U.deep_copy(f.node.code)
		if Code.set_inputs(c, inputs, type(opts) == "table" and opts.replace == true) then
			draft:update(sid, { code = c })
		end
	end)
	env.Rerun = api("Rerun", function(id)
		local f, sid = script(id)
		if f.node.code.held then
			-- a program that came with an imported file runs only when a person
			-- runs it (Run in Properties), never on an agent's word
			error("This script came with an imported file and has not been run. Ask the person to run it from Properties.", 0)
		end
		local c = U.deep_copy(f.node.code)
		c.stale, c.key = true, nil
		draft:update(sid, { code = c })
	end)
	-- (as last drawn: a snippet can't run another script, zeron.eval refuses)
	env.Script = api("Script", function(id)
		local f = script(id)
		local c = f.node.code
		return {
			uri = c.uri, lang = c.lang, inputs = U.deep_copy(c.inputs or {}), params = U.deep_copy(c.params), error = U.deep_copy(c.error),
			ran = U.deep_copy(c.ran), history = U.deep_copy(c.history), bound = U.deep_copy(c.bound), logs = U.deep_copy(c.logs),
			warnings = U.deep_copy(c.warnings), held = c.held == true, version = Assets.version(snap, c.uri),
		}
	end)
	env.ConvertToLayers = api("ConvertToLayers", function(id)
		local f = script(id)
		local copy = Code.detach(f.node, function() return draft:new_id() end)
		f.list[f.index] = copy
		draft.index = nil
		draft:changed_id(copy.id)
		return copy.id
	end)
end

return M
