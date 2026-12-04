
local sessions = require("@account/sessions")
local Agent = require("@app/screens/chat/links/agent")

local M = {}

export type Ctx = {
	owner: string,
	device: string?,
	here: boolean,
	root: string?,
	base_dir: string?,
	doc: "chat" | "preview",
	agent_cmds: { string }?,
	agent_key: string,
	panel: string?,
	in_panel: boolean,
}

export type Options = { doc: ("chat" | "preview")?, base_dir: string?, agent_cmds: { string }?, panel: any? }

function M.build(owner: any, opts: Options?): Ctx?
	if type(owner) ~= "table" or type(owner.id) ~= "string" or owner.id == "" then
		return nil
	end
	local o = opts or {}
	local root = if type(owner.cwd) == "string" and owner.cwd ~= "" then owner.cwd else nil
	local device = if type(owner.device) == "string" and owner.device ~= "" then owner.device else nil
	local here = device == nil or device == sessions.here:peek()
	local doc = o.doc or "chat"
	local panel: string? = nil
	local in_panel = true
	local p = o.panel
	if type(p) == "table" and type(p.id) == "string" and p.id ~= "" and p.id ~= owner.id then
		panel = p.id
		local p_root = if type(p.cwd) == "string" and p.cwd ~= "" then p.cwd else nil
		local p_device = if type(p.device) == "string" and p.device ~= "" and p.device ~= sessions.here:peek() then p.device else nil
		in_panel = p_root ~= nil and p_root == root and p_device == (if here then nil else device)
	end
	return {
		owner = owner.id,
		device = if here then nil else device,
		here = here,
		root = root,
		base_dir = o.base_dir or (if doc == "chat" then root else nil),
		doc = doc,
		agent_cmds = o.agent_cmds,
		agent_key = if o.agent_cmds and #o.agent_cmds > 0 then Agent.key_of(o.agent_cmds) else "",
		panel = panel,
		in_panel = in_panel,
	}
end

function M.with(ctx: Ctx, cmds: { string }, key: string?): Ctx
	local c = table.clone(ctx)
	if #cmds == 0 then
		c.agent_cmds = nil
		c.agent_key = ""
	else
		c.agent_cmds = cmds
		c.agent_key = key or Agent.key_of(cmds)
	end
	return c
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
	if a.panel ~= b.panel or a.in_panel ~= b.in_panel then
		return false
	end
	return a.agent_key == b.agent_key
end

return M
