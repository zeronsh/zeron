-- What a transcript's links are resolved against (plan §5.1), built once
-- for a transcript, a lane or a preview — not per link — and sent with
-- every `links.resolve`:
--
--   Context.build(owner, opts?)   Ctx, or nil without a chat
--   Context.same(a, b)            whether two are one (a view keeps its Ctx
--                                 while this holds, so it stays one table)
--
-- `owner`: the chat that owns the words — a session as `store.session`
-- has it (`{ id, cwd?, device? }`; a lane's reply: the lane's chat, not the
-- one on show). `opts`:
--   doc        "chat" (default) or "preview" (a Markdown file in the Files pane)
--   base_dir   the folder a document's relative paths are written against,
--              whole; a chat's is its root (the default), a preview's the
--              folder of its file
--   agent_cmds the commands of the exec rows above the reply, oldest first
--              (left empty until the host reads them: T3b)
--
-- Ctx: { owner, device?, here, root?, base_dir?, doc, agent_cmds? }.
-- `device` is nil for this Mac (its id never goes out for it); `here` says
-- so, for what only this Mac can do (open in the default app, Reveal).

local sessions = require("@account/sessions")

local M = {}

export type Ctx = {
	owner: string,
	device: string?,
	here: boolean,
	root: string?,
	base_dir: string?,
	doc: "chat" | "preview",
	agent_cmds: { string }?,
}

export type Options = { doc: ("chat" | "preview")?, base_dir: string?, agent_cmds: { string }? }

function M.build(owner: any, opts: Options?): Ctx?
	if type(owner) ~= "table" or type(owner.id) ~= "string" or owner.id == "" then
		return nil
	end
	local o = opts or {}
	local root = if type(owner.cwd) == "string" and owner.cwd ~= "" then owner.cwd else nil
	local device = if type(owner.device) == "string" and owner.device ~= "" then owner.device else nil
	local here = device == nil or device == sessions.here:peek()
	local doc = o.doc or "chat"
	return {
		owner = owner.id,
		device = if here then nil else device,
		here = here,
		root = root,
		base_dir = o.base_dir or (if doc == "chat" then root else nil),
		doc = doc,
		agent_cmds = o.agent_cmds,
	}
end

function M.same(a: Ctx?, b: Ctx?): boolean
	if a == b then
		return true
	end
	if not a or not b then
		return false
	end
	if a.owner ~= b.owner or a.device ~= b.device or a.root ~= b.root or a.base_dir ~= b.base_dir or a.doc ~= b.doc then
		return false
	end
	local x, y = a.agent_cmds, b.agent_cmds
	if (x == nil) ~= (y == nil) then
		return false
	end
	if x and y then
		if #x ~= #y then
			return false
		end
		for i, c in x do
			if y[i] ~= c then
				return false
			end
		end
	end
	return true
end

return M
