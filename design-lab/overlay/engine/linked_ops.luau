--!nonstrict
-- Edit ops for linked libraries and token management (Pen parity 093-099),
-- registered into engine/ops' RUN by parity/p14_libraries.py. Each runs on a
-- draft, so a call's ops commit as one undo step (Designs.commit compares
-- the whole doc, `libraries` and `tokens` included).

local U = require("./util")
local Resolve = require("./resolve")
local Linked = require("./linked")

local M = {}

local function changed_tokens(draft: any)
	draft.tokens_changed = true
	draft.var_ctx_ = nil
end

local function note(draft: any, key: string, value: any)
	draft.library_reports = draft.library_reports or {}
	table.insert(draft.library_reports, { op = key, report = value })
end

-- New ids the draft must treat as taken (and its index rebuilt).
local function adopt(draft: any)
	Resolve.walk(draft.d.doc.children, function(n)
		if type(n.id) == "string" then
			draft.ids[n.id] = true
		end
		return true
	end)
	draft:stale()
end

local function clean(n: any): any
	if type(n) ~= "table" then
		return n
	end
	for k in table.clone(n) do
		if type(k) == "string" and string.sub(k, 1, 2) == "__" then
			n[k] = nil
		end
	end
	for _, c in U.list(n.children) do
		clean(c)
	end
	return n
end

local function guarded(draft: any, f: () -> any): any
	local ok, r = pcall(f)
	if not ok then
		draft:fail(if type(r) == "table" and r.draft_error then r.draft_error else tostring(r))
	end
	return r
end

-- Every op's fields (reports/14-contract.md). `required` must be present,
-- `alias` names accepted for a field ({ alias = field }); others are ignored.
M.FIELDS = {
	linkLibrary = { required = { "snap" }, optional = { "prefix", "pin", "watch", "decisions", "src", "uri", "deps" } },
	updateLibrary = { required = { "snap" }, optional = { "prefix", "pin", "watch", "decisions", "src", "uri", "deps" } },
	setLibrary = { required = { "lid" }, optional = { "pin", "watch" } },
	unlinkLibrary = { required = { "lid" } },
	detachLibrary = { required = { "lid" } },
	substituteLibrary = { required = { "lid" }, optional = { "at" } },
	relinkLibrary = { required = { "lid", "snap" }, optional = { "decisions" } },
	pasteResolved = { required = {}, optional = { "clip", "decisions", "into", "at", "parent", "index", "page" } },
	moveTokens = { required = { "names", "group" } },
	renameTokens = { required = { "map" } },
	duplicateToken = { required = { "name" }, optional = { "to" }, alias = { from = "name" } },
	deleteTokens = { required = { "names" }, optional = { "how" } },
	localizeTokens = { required = { "names" } },
}

-- An op with its aliases resolved, or why it can't run.
function M.normalize(name: string, op: any): (any, string?)
	local spec = M.FIELDS[name]
	if not spec or type(op) ~= "table" then
		return op, nil
	end
	local out = op
	for alias, field in (spec.alias or {}) do
		if out[field] == nil and out[alias] ~= nil then
			out = table.clone(out)
			out[field] = out[alias]
		end
	end
	for _, k in spec.required do
		if out[k] == nil then
			return nil, `{name} needs {k}`
		end
	end
	return out, nil
end

function M.install(RUN: any, Ops: any)
	RUN.linkLibrary = function(draft, op, made)
		if type(op.snap) ~= "table" then
			draft:fail("linkLibrary needs snap (a library revision)")
		end
		local r = guarded(draft, function()
			return Linked.link(draft.d.doc, op.snap, { prefix = op.prefix, pin = op.pin, watch = op.watch, decisions = op.decisions, src = op.src, uri = op.uri })
		end)
		adopt(draft)
		changed_tokens(draft)
		note(draft, "linkLibrary", r)
	end
	-- (the same, named for History: moving to another revision)
	RUN.updateLibrary = RUN.linkLibrary

	RUN.setLibrary = function(draft, op)
		local e = draft.d.doc.libraries and draft.d.doc.libraries[op.lid]
		if not e then
			draft:fail("that library isn't linked")
		end
		if op.pin ~= nil then
			e.pin = op.pin == true
		end
		if op.watch ~= nil then
			e.watch = op.watch == true
		end
	end

	RUN.unlinkLibrary = function(draft, op)
		local r = guarded(draft, function()
			return Linked.unlink(draft.d.doc, op.lid)
		end)
		adopt(draft)
		changed_tokens(draft)
		note(draft, "unlinkLibrary", r)
	end

	RUN.detachLibrary = function(draft, op)
		local doc = draft.d.doc
		local resolver = Resolve.new(doc)
		local r = guarded(draft, function()
			return Linked.detach(doc, op.lid, function(inst)
				local c, ok = resolver:expand(U.deep_copy(inst), {})
				if not ok then
					return nil
				end
				c = clean(c)
				-- a detached copy is a plain frame with the Instance's place
				c.type = if c.type == "instance" then "frame" else c.type
				c.reusable = nil
				c.variant = nil
				c.ref = nil
				c.descendants = nil
				c.id = inst.id
				c.x, c.y = inst.x, inst.y
				-- inner ids: fresh, so they can't collide with the library's
				local function renew(n)
					for _, k in U.list(n.children) do
						k.id = draft:new_id()
						renew(k)
					end
				end
				renew(c)
				return c
			end)
		end)
		adopt(draft)
		changed_tokens(draft)
		note(draft, "detachLibrary", r)
	end

	RUN.substituteLibrary = function(draft, op)
		local r = guarded(draft, function()
			return Linked.substitute(draft.d.doc, op.lid, op.at)
		end)
		adopt(draft)
		changed_tokens(draft)
		note(draft, "substituteLibrary", r)
	end

	RUN.relinkLibrary = function(draft, op)
		if type(op.snap) ~= "table" then
			draft:fail("relinkLibrary needs snap (the library to use)")
		end
		local r = guarded(draft, function()
			return Linked.relink(draft.d.doc, op.lid, op.snap, { decisions = op.decisions })
		end)
		adopt(draft)
		changed_tokens(draft)
		note(draft, "relinkLibrary", r)
	end

	-- Paste with token decisions and library choices (Linked.paste_prepare),
	-- then the ordinary paste.
	RUN.pasteResolved = function(draft, op, made)
		local clip = op.clip or Ops.clipboard
		if type(clip) ~= "table" or clip.zeronDesignClip ~= 1 then
			draft:fail("paste: nothing to paste")
		end
		local doc = draft.d.doc
		if clip.source == draft.d.did then
			RUN.paste(draft, { clip = clip, into = op.into, at = op.at, parent = op.parent, index = op.index, page = op.page }, made)
			return
		end
		local prepared, report = Linked.paste_prepare(doc, clip, op.decisions)
		if type(prepared.themes) == "table" then
			Linked.merge_themes(doc, prepared.themes)
		end
		-- tokens first (aliases included), then the nodes
		local add = {}
		for name, tok in (prepared.tokens or {}) do
			if doc.tokens == nil or doc.tokens[name] == nil then
				add[name] = tok
			end
		end
		if next(add) then
			draft:set_tokens(add, false)
		end
		prepared.tokens = {}
		RUN.paste(draft, { clip = prepared, into = op.into, at = op.at, parent = op.parent, index = op.index, page = op.page }, made)
		changed_tokens(draft)
		note(draft, "pasteResolved", report)
	end

	RUN.moveTokens = function(draft, op)
		if type(op.names) ~= "table" or type(op.group) ~= "string" then
			draft:fail("moveTokens needs names and group")
		end
		local map = guarded(draft, function()
			return Linked.move_tokens(draft.d.doc, op.names, op.group)
		end)
		changed_tokens(draft)
		note(draft, "moveTokens", map)
	end

	RUN.renameTokens = function(draft, op)
		if type(op.map) ~= "table" then
			draft:fail("renameTokens needs map")
		end
		guarded(draft, function()
			Linked.rename_tokens(draft.d.doc, op.map)
		end)
		changed_tokens(draft)
	end

	RUN.duplicateToken = function(draft, op)
		local new = guarded(draft, function()
			return Linked.duplicate_token(draft.d.doc, op.name, op.to)
		end)
		changed_tokens(draft)
		note(draft, "duplicateToken", new)
	end

	RUN.deleteTokens = function(draft, op)
		if type(op.names) ~= "table" then
			draft:fail("deleteTokens needs names")
		end
		local r = guarded(draft, function()
			return Linked.delete_tokens(draft.d.doc, op.names, op.how or "bake")
		end)
		changed_tokens(draft)
		note(draft, "deleteTokens", r)
	end

	-- A library token made the Design's own (so updates leave it alone).
	RUN.localizeTokens = function(draft, op)
		for _, name in U.list(op.names) do
			local tok = draft.d.doc.tokens and draft.d.doc.tokens[name]
			if tok then
				tok.lib = nil
			end
		end
		changed_tokens(draft)
	end

	-- fields checked (and aliases resolved) before each op runs
	for name in M.FIELDS do
		local run = RUN[name]
		if run then
			RUN[name] = function(draft, op, made)
				local o, why = M.normalize(name, op)
				if why then
					draft:fail(why)
				end
				return run(draft, o, made)
			end
		end
	end
	for _, name in { "linkLibrary", "updateLibrary", "setLibrary", "unlinkLibrary", "detachLibrary", "substituteLibrary", "relinkLibrary", "pasteResolved", "moveTokens", "renameTokens", "duplicateToken", "deleteTokens", "localizeTokens" } do
		if Ops.NAMES and not table.find(Ops.NAMES, name) then
			table.insert(Ops.NAMES, name)
		end
	end
end

return M
