local M = {}

export type Transport = "http" | "sse" | "stdio"
export type AuthKind = "none" | "oauth" | "bearer" | "headers"
export type Storage = "vault" | "local"
export type ServerStatus = "connected" | "needsAuth" | "authorizing" | "reauthRequired" | "error" | "disabled"

export type Preset = {
	id: string,
	name: string,
	description: string,
	category: string,
	url: string,
	transport: Transport,
	authKind: AuthKind,
	docsUrl: string,
	icon: string,
	headerName: string?,
}

export type Server = {
	id: string,
	name: string,
	preset: string?,
	transport: Transport,
	url: string?,
	command: string?,
	args: { string },
	envKeys: { string },
	authKind: AuthKind,
	headerKeys: { string },
	enabled: boolean,
	storage: Storage,
	status: ServerStatus,
	accountLabel: string?,
	agentName: string?,
	lastError: string?,
	scopes: { string },
	updatedAt: number,
}

export type Request = {
	id: string,
	action: "add" | "remove" | "setEnabled",
	preset: string?,
	name: string?,
	url: string?,
	authKind: AuthKind?,
	command: string?,
	args: { string }?,
	accountLabel: string?,
	server: string?,
	enabled: boolean?,
	reason: string?,
	chatId: string?,
	title: string,
	status: "pending" | "approved" | "declined" | "failed",
	serverId: string?,
	error: string?,
	createdAt: number,
}

export type Snapshot = {
	loaded: boolean,
	storage: Storage,
	vaultAvailable: boolean,
	presets: { Preset },
	servers: { Server },
	requests: { Request }?,
}

export type AuthFlow = {
	phase: "authorizing" | "error" | "done",
	flowId: string?,
	error: string?,
}

export type UpsertRequest = {
	id: string?,
	name: string,
	preset: string?,
	transport: Transport,
	url: string?,
	command: string?,
	args: { string }?,
	env: { [string]: string }?,
	authKind: AuthKind,
	bearerToken: string?,
	headers: { [string]: string }?,
	enabled: boolean?,
	localOnly: boolean?,
	oauthClientId: string?,
	oauthClientSecret: string?,
	oauthScopes: { string }?,
	accountLabel: string?,
}

export type StartAuthRequest = {
	id: string,
	clientId: string?,
	clientSecret: string?,
	scopes: { string }?,
}

M.now = ui.shared("mcp.servers", {
	loaded = false,
	storage = "local",
	vaultAvailable = false,
	presets = {},
	servers = {},
} :: Snapshot)

M.auth_flows = ui.shared("mcp.auth", {} :: { [string]: AuthFlow })

function M.refresh(): any
	return ui.call("mcp.refresh", nil)
end

function M.upsert(req: UpsertRequest): any
	return ui.call("mcp.upsert", req)
end

function M.set_enabled(id: string, enabled: boolean): any
	return ui.call("mcp.set_enabled", { id = id, enabled = enabled })
end

function M.delete(id: string): any
	return ui.call("mcp.delete", { id = id })
end

function M.start_auth(req: StartAuthRequest | string): any
	local body: StartAuthRequest = if type(req) == "string" then { id = req } else req
	return ui.call("mcp.start_auth", body)
end

function M.cancel_auth(id: string, flow_id: string?): any
	return ui.call("mcp.cancel_auth", { id = id, flowId = flow_id })
end

function M.resolve_request(id: string, approve: boolean): any
	return ui.call("mcp.resolve_request", { id = id, approve = approve })
end

function M.disconnect_auth(id: string): any
	return ui.call("mcp.disconnect_auth", { id = id })
end

-- A connector's tools (`mcp.tools`, src/mcp.rs: the engine's
-- `ListMcpServerTools`), on this machine or `device`: each `{ server, name,
-- description, readOnly? }` (`readOnly`: the tool's own hint, when it gives
-- one). Asked once a connector and machine, as a screen shows them
-- (`want_tools`, from an effect), and kept for the window:
--
--   mcp.tools_of(id, device?)   { state = "loading" | "ready" | "failed" |
--                               "unavailable", tools, error? } (tracked);
--                               "unavailable": this build's host has no
--                               such call yet
--   mcp.want_tools(id, device?) ask for them, unless asked already
--   mcp.reload_tools(id, device?)  ask again (a failure's Retry)
export type ToolInfo = { server: string?, name: string, description: string?, readOnly: boolean? }
export type Tools = { state: string, tools: { ToolInfo }, error: string? }

M.tools = ui.state("mcp_tools", {} :: { [string]: Tools })
local LOADING: Tools = table.freeze({ state = "loading", tools = table.freeze({}) :: any }) :: any

function M.tools_key(id: string, device: string?): string
	return `{id}@{device or ""}`
end
local tools_key = M.tools_key

function M.tools_of(id: string, device: string?): Tools
	return M.tools:get()[tools_key(id, device)] or LOADING
end

local function settle(key: string, v: Tools)
	M.tools:set_key({ key }, v)
end

-- A reply's list: the tools themselves, or `{ tools }`.
local function listed(reply: any): { ToolInfo }
	local list = if type(reply) == "table" and type(reply.tools) == "table" then reply.tools else reply
	local out: { ToolInfo } = {}
	for _, t in (if type(list) == "table" then list else {}) :: { any } do
		if type(t) == "table" and type(t.name) == "string" then
			table.insert(out, t)
		end
	end
	return out
end

function M.reload_tools(id: string, device: string?)
	local key = tools_key(id, device)
	settle(key, LOADING)
	local ok, p = pcall(function(): any
		return ui.call("mcp.tools", { id = id, device = device })
	end)
	if not ok then
		local why = tostring(p)
		local missing = string.find(why, "no host action named", 1, true) ~= nil
		settle(key, { state = if missing then "unavailable" else "failed", tools = {}, error = why })
		return
	end
	p:after(function(reply: any)
		settle(key, { state = "ready", tools = listed(reply) })
	end, function(err: any)
		local why = if type(err) == "table" and type(err.message) == "string" then err.message else tostring(err)
		settle(key, { state = "failed", tools = {}, error = why })
	end)
end

function M.want_tools(id: string, device: string?)
	if M.tools:peek()[tools_key(id, device)] == nil then
		M.reload_tools(id, device)
	end
end

return M
