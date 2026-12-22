--!nonstrict
-- The `code` edit op: script nodes changed by hand (the Properties panel,
-- the palette) as one undo step through the service's `edit` call.
--
--   { op = "code", action = "inputs",  id, inputs, replace? }   set inputs (null unsets)
--   { op = "code", action = "rerun",   id }                     draw again now
--   { op = "code", action = "file",    id, uri }                run another asset
--   { op = "code", action = "write",   id?, path, text, expected? }  save an asset (kept on undo)
--   { op = "code", action = "detach",  id }                     convert to editable layers
--   { op = "code", action = "copy",    id }                     an editable copy beside it
--   { op = "code", action = "restore", id }                     a converted frame live again
--   { op = "code", action = "history", id, index }              inputs from history
--   { op = "code", action = "create",  parent?, uri, source?, inputs?, x?, y?, width?, height?, name? }
--
-- Approvals (code_assets): only an edit the person makes (the window's
-- `edit` call marks its draft `person`) approves a program — making a node
-- with its source, saving in the editor, or Run on a held node, which must
-- name the digest of the text it showed. The same ops from anywhere else
-- change the document and files but approve nothing, so what they bring
-- is drawn held.
local Code = require("./code_node")
local Assets = require("./code_assets")
local U = require("./util")

local M = {}

local function fail(msg)
	error({ draft_error = msg }, 0)
end

local function code_node(draft, id)
	if type(id) ~= "string" then fail("Pick a script node") end
	local f = draft:find(id)
	if not f then fail("No layer " .. id) end
	return f
end

local function script_of(draft, id)
	local f = code_node(draft, id)
	if type(f.node.code) ~= "table" then fail("\"" .. tostring(f.node.name) .. "\" is not a script node") end
	return f
end

local function put_code(draft, id, c)
	draft:update(id, { code = c })
end

local function replace_node(draft, f, node)
	f.list[f.index] = node
	draft.index = nil
	draft:changed_id(node.id)
end

local A = {}

function A.inputs(draft, op)
	local f = script_of(draft, op.id)
	local c = U.deep_copy(f.node.code)
	if type(op.inputs) ~= "table" and type(op.unset) ~= "table" then fail("inputs is a table") end
	local inputs = U.deep_copy(op.inputs or {})
	for _, name in (op.unset or {}) do
		if type(name) == "string" then inputs[name] = U.NULL end
	end
	if Code.set_inputs(c, inputs, op.replace == true) then
		put_code(draft, op.id, c)
	end
end

function A.history(draft, op)
	local f = script_of(draft, op.id)
	local c = U.deep_copy(f.node.code)
	local h = c.history and c.history[op.index]
	if not h then fail("No such history entry") end
	Code.set_inputs(c, h.inputs, true)
	put_code(draft, op.id, c)
end

local function sha_of(draft, c)
	local text = Code.source_of(draft.d.did, c)
	return if text then Assets.sha256(text) else nil
end

function A.rerun(draft, op)
	local f = script_of(draft, op.id)
	if f.node.code.held then
		-- the person runs a program nobody approved: exactly the text shown
		if not draft.person then fail("Only the person can run this script (it came with an import or changed outside the editor)") end
		local sha = sha_of(draft, f.node.code)
		if not sha then fail("This script's file is missing") end
		if type(op.digest) ~= "string" or op.digest ~= sha then
			fail("The script changed since it was shown. Look at it again before running it.")
		end
		Assets.approve(draft.d.did, sha, "person")
		local n = U.deep_copy(f.node)
		Code.release(n)
		replace_node(draft, f, n)
		return
	end
	local c = U.deep_copy(f.node.code)
	c.stale = true
	c.key = nil
	put_code(draft, op.id, c)
end

function A.file(draft, op)
	local f = script_of(draft, op.id)
	local p, why = Assets.check_path(op.uri)
	if not p then fail(why) end
	local c = U.deep_copy(f.node.code)
	c.uri = p
	c.lang = Code.lang_of(p, c.lang)
	c.key = nil
	-- the inline copy was the old file's
	if p ~= f.node.code.uri then
		c.source = nil
		c.params = nil
	end
	put_code(draft, op.id, c)
end

function A.write(draft, op)
	local did = draft.d.did
	local path = op.path
	if path == nil and op.id then
		path = script_of(draft, op.id).node.code.uri
	end
	local ok, err = pcall(Assets.write, did, path, op.text, op.expected)
	if not ok then fail(Assets.message(err)) end
	-- the person saving in the editor runs what they wrote
	if draft.person and type(op.text) == "string" then
		Assets.approve(did, Assets.sha256(op.text), "person")
	end
	-- the nodes running it draw at the commit (their source digest moved);
	-- touching them makes the step hold their new children
	local canon = Assets.check_path(path)
	for _, id in Code.users(draft.d.doc, canon) do
		draft:changed_id(id)
	end
	-- (the nodes running it draw at the commit: approved text runs, other
	-- text is drawn held)
end

function A.detach(draft, op)
	local f = script_of(draft, op.id)
	local copy = Code.detach(f.node, function() return draft:new_id() end)
	replace_node(draft, f, copy)
	return copy.id
end

function A.copy(draft, op, made)
	local f = script_of(draft, op.id)
	local copy = Code.detach(f.node, function() return draft:new_id() end)
	copy.id = draft:new_id()
	copy.name = (f.node.name or "Script") .. " layers"
	if type(copy.x) == "number" and type(copy.width) == "number" then
		copy.x += copy.width + 40
	end
	table.insert(f.list, f.index + 1, copy)
	draft.index = nil
	draft:changed_id(copy.id)
	if made then table.insert(made, { name = copy.name, id = copy.id }) end
	return copy.id
end

function A.restore(draft, op)
	local f = code_node(draft, op.id)
	local n = U.deep_copy(f.node)
	if not Code.restore(n) then fail("This layer was not made by a script") end
	replace_node(draft, f, n)
end

function A.create(draft, op, made)
	local did = draft.d.did
	local p, why = Assets.check_path(op.uri)
	if not p then fail(why) end
	if type(op.source) == "string" then
		-- a different file already at the path: the next free name beside it
		local existing = Assets.try_read(did, p)
		if existing ~= nil and existing ~= op.source then
			local stem, ext = string.match(p, "^(.-)(%.%w+)$")
			for i = 2, 999 do
				local q = stem .. "-" .. i .. ext
				local t = Assets.try_read(did, q)
				if t == nil or t == op.source then
					p = q
					break
				end
			end
		end
		if Assets.version(did, p) == nil then
			local ok, err = pcall(Assets.write, did, p, op.source, -1)
			if not ok then fail(Assets.message(err)) end
		end
		if draft.person then Assets.approve(did, Assets.sha256(op.source), "person") end
	end
	local node = Code.new_node(nil, { uri = p, inputs = op.inputs, x = op.x, y = op.y, width = op.width, height = op.height, name = op.name or string.match(p, "([^/]+)%.%w+$") })
	local id = draft:insert(if type(op.parent) == "string" then op.parent else nil, node)
	if made then table.insert(made, { name = node.name, id = id }) end
	return id
end

function M.run(draft, op, made)
	local f = A[op.action]
	if not f then fail("Unknown script action " .. tostring(op.action)) end
	return f(draft, op, made)
end

return M
