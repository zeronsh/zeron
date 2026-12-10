--!strict
-- What a bot may use, as the app shows it: the engine's own reading of
-- grants (crates/proto orchestration/grants.rs `Grants::effective` and
-- `level`), written again here to draw it, never to decide it (the engine
-- holds and checks every call). Grants are in the scripts' shape
-- (src/orchestration.rs): `{ connectors = { [server] = { reads, writes,
-- tools = { [tool] = level } } }, skills?, plugins, message = { kind, bots? } }`,
-- levels "off" | "ask" | "allowed". Pure.
--
-- A connector shows at one of four levels, its reads' and writes' pair:
--   off      reads off, writes off
--   reads    reads allowed, writes off
--   ask      writes ask you (reads allowed)
--   allowed  reads and writes allowed
--
--   grants.effective(account, bot)     the two combined, the stricter winning
--   grants.connector(g, server)        its { reads, writes, tools } (a
--                                      connector neither names: reads
--                                      allowed, writes ask you)
--   grants.connector_level(g, server)  one of the four
--   grants.tool_level(g, server, tool, read_only?)  "off" | "ask" | "allowed"
--   grants.with_level(g, server, level)   a copy of `g` (a bot's own) with
--                                      the connector at one of the four
--   grants.with_tool(g, server, tool, level?)  … with one tool's own level
--                                      (nil: its connector's again)
--   grants.changed(account, bot, server)  whether the bot's own differs
--                                      from the account's default
--   grants.enforced(o, server)         false when the engine says Asks you
--                                      can't be held for this bot
--                                      (a shell with network): nil when it
--                                      says nothing

local M = {}

local RANK: { [string]: number } = { off = 0, ask = 1, allowed = 2 }

local function known(l: string?): string
	return if l and RANK[l] then l else "off"
end

local function stricter(a: string?, b: string?): string
	local x, y = known(a), known(b)
	return if RANK[y] < RANK[x] then y else x
end

M.ACCOUNT_DEFAULT = table.freeze({ reads = "allowed", writes = "ask", tools = table.freeze({}) })
local OPEN = table.freeze({ reads = "allowed", writes = "allowed", tools = table.freeze({}) })

local function connectors(g: any): { [string]: any }
	return if type(g) == "table" and type(g.connectors) == "table" then g.connectors else {}
end

function M.effective(account: any, bot: any): any
	local a_c, b_c = connectors(account), connectors(bot)
	local out: { [string]: any } = {}
	local servers: { [string]: boolean } = {}
	for k in a_c do
		servers[k] = true
	end
	for k in b_c do
		servers[k] = true
	end
	for server in servers do
		local a = a_c[server] or M.ACCOUNT_DEFAULT
		local b = b_c[server] or OPEN
		local tools: { [string]: string } = {}
		for t, l in a.tools or {} do
			tools[t] = stricter(l, (b.tools or {})[t] or "allowed")
		end
		for t, l in b.tools or {} do
			tools[t] = stricter((a.tools or {})[t] or "allowed", l)
		end
		out[server] = { reads = stricter(a.reads or "allowed", b.reads or "allowed"), writes = stricter(a.writes or "allowed", b.writes or "allowed"), tools = tools }
	end
	local a_m = if type(account) == "table" then account.message else nil
	local b_m = if type(bot) == "table" then bot.message else nil
	return {
		connectors = out,
		skills = M.skills(account, bot),
		plugins = if type(bot) == "table" and type(bot.plugins) == "table" then bot.plugins else {},
		message = M.message(a_m, b_m),
	}
end

-- Skills: both lists when both say one, else whichever does (nil: every
-- skill on its machine).
function M.skills(account: any, bot: any): { string }?
	local a = if type(account) == "table" then account.skills else nil
	local b = if type(bot) == "table" then bot.skills else nil
	if type(a) == "table" and type(b) == "table" then
		local out: { string } = {}
		for _, x in a do
			if table.find(b, x) then
				table.insert(out, x)
			end
		end
		return out
	end
	return if type(a) == "table" then a elseif type(b) == "table" then b else nil
end

local function kind_of(m: any): string
	return if type(m) == "table" then (m.kind or "all") elseif type(m) == "string" then m else "all"
end

-- The stricter of two message grants: the bots both allow.
function M.message(a: any, b: any): any
	local ka, kb = kind_of(a), kind_of(b)
	if ka == "none" or kb == "none" then
		return { kind = "none" }
	elseif ka == "all" then
		return if kb == "all" then { kind = "all" } else b
	elseif kb == "all" then
		return a
	end
	local out: { string } = {}
	for _, id in a.bots or {} do
		if table.find(b.bots or {}, id) then
			table.insert(out, id)
		end
	end
	return { kind = "bots", bots = out }
end

function M.connector(g: any, server: string): any
	return connectors(g)[server] or M.ACCOUNT_DEFAULT
end

function M.level_of(c: any): string
	local reads, writes = known(c.reads), known(c.writes)
	if writes == "off" then
		return if reads == "off" then "off" else "reads"
	end
	return writes
end

function M.connector_level(g: any, server: string): string
	return M.level_of(M.connector(g, server))
end

function M.pair(level: string): (string, string)
	if level == "off" then
		return "off", "off"
	elseif level == "reads" then
		return "allowed", "off"
	elseif level == "ask" then
		return "allowed", "ask"
	end
	return "allowed", "allowed"
end

function M.tool_level(g: any, server: string, tool: string, read_only: boolean?): string
	local c = M.connector(g, server)
	local own = (c.tools or {})[tool]
	if own then
		return known(own)
	end
	return known(if read_only == true then c.reads else c.writes)
end

local function copy(g: any): any
	local out = if type(g) == "table" then table.clone(g) else {}
	out.connectors = table.clone(connectors(g))
	return out
end

function M.with_level(g: any, server: string, level: string): any
	local out = copy(g)
	local was = out.connectors[server]
	local reads, writes = M.pair(level)
	out.connectors[server] = { reads = reads, writes = writes, tools = if was then table.clone(was.tools or {}) else {} }
	return out
end

function M.with_tool(g: any, server: string, tool: string, level: string?): any
	local out = copy(g)
	local was = out.connectors[server] or OPEN
	local one = { reads = was.reads, writes = was.writes, tools = table.clone(was.tools or {}) }
	one.tools[tool] = level
	out.connectors[server] = one
	return out
end

function M.changed(account: any, bot: any, server: string): boolean
	local own = connectors(bot)[server]
	if not own then
		return false
	end
	local a = M.connector(account, server)
	if M.level_of(own) ~= M.level_of(a) then
		return true
	end
	return next(own.tools or {}) ~= nil
end

function M.enforced(o: any, server: string): boolean?
	if type(o) ~= "table" then
		return nil
	end
	local by = o.enforced
	if type(by) == "table" and by[server] ~= nil then
		return by[server] == true
	end
	local c = connectors(o.grants)[server]
	if type(c) == "table" and c.enforced ~= nil then
		return c.enforced == true
	end
	return nil
end

return M
