--!strict
-- Bots as the wire has them: what the app sends for the engine's bots
-- contract (crates/proto orchestration/{grants,trigger,flow}.rs, camel
-- case), made from the shapes the host gives scripts (snake case, times in
-- Unix seconds: src/orchestration.rs). Pure: account/orchestration sends
-- them.
--
--   wire.grants(g)                   `setGrants`'s grants
--   wire.trigger(t)                  `putTrigger`'s trigger
--   wire.workflow(w) / wire.flow(f)  a workflow (its Bot and Action steps
--                                    too), `putFlow`'s flow
--   wire.resolve(ask, verdict, words?, args?)  the `resolveAction` op
--   wire.iso(secs?)                  a Unix time as the wire's date

local M = {}

-- A Unix time as the wire's (RFC 3339, UTC); now when there's none.
function M.iso(secs: number?): string
	return os.date("!%Y-%m-%dT%H:%M:%SZ", math.floor(secs or os.time())) :: string
end

-- (The wire's empty map can't be an empty Luau table, which reads as a
-- list: left out instead, each map defaulting to empty.)
local function non_empty(t: any): any
	return if type(t) == "table" and next(t) ~= nil then t else nil
end

-- Grants: `message` "all" (left out: the default), "none" or `{ bots }`.
function M.grants(g: any): { [string]: any }
	local out: { [string]: any } = {}
	local connectors: { [string]: any } = {}
	for id, c in (if type(g) == "table" then g.connectors else nil) or {} do
		-- (A class left out is its default: reads Allowed, writes Asks you.)
		local one: { [string]: any } = { reads = c.reads, writes = c.writes }
		one.tools = non_empty(c.tools)
		connectors[id] = one
	end
	out.connectors = non_empty(connectors)
	if type(g) ~= "table" then
		return out
	end
	out.skills = if type(g.skills) == "table" then g.skills else nil
	out.plugins = non_empty(g.plugins)
	local m = g.message
	local kind = if type(m) == "table" then m.kind elseif type(m) == "string" then m else "all"
	if kind == "bots" then
		out.message = { bots = (m :: any).bots or {} }
	elseif kind == "none" then
		out.message = "none"
	end
	return out
end

local SOURCE_KEYS: { [string]: string } = { every_minutes = "everyMinutes", weekdays_only = "weekdaysOnly", hook_id = "hookId" }

function M.trigger(t: any): { [string]: any }
	local source: { [string]: any } = {}
	for k, v in t.source or {} do
		source[SOURCE_KEYS[k] or k] = v
	end
	if type(source.at) == "table" and #source.at == 0 then
		source.at = nil
	end
	local then_ = t["then"] or { kind = "wake", prompt = "" }
	local out: { [string]: any } = {
		id = t.id,
		botId = t.bot_id,
		enabled = t.enabled ~= false,
		source = source,
		["then"] = if then_.kind == "start_flow" then { kind = "startFlow", flowId = then_.flow_id } else { kind = "wake", prompt = then_.prompt or "" },
		createdAt = M.iso(t.created),
		updatedAt = M.iso(t.updated),
	}
	local g = t.gate
	if type(g) == "table" and ((g.dedupe_key or "") ~= "" or #(g.matches or {}) > 0) then
		local gate: { [string]: any } = {}
		if (g.dedupe_key or "") ~= "" then
			gate.dedupeKey = g.dedupe_key
		end
		if #(g.matches or {}) > 0 then
			gate.matches = g.matches
		end
		out.gate = gate
	end
	return out
end

-- The team JSON (ds/orch_flow's export), and a step's `uses`, `action` and
-- `deviceId`.
function M.workflow(w: any): { [string]: any }
	local nodes = {}
	for _, n in w.nodes or {} do
		local one: { [string]: any } = {
			id = n.id,
			kind = n.kind,
			name = n.name,
			x = n.x or 0,
			y = n.y or 0,
			instructions = n.instructions or "",
			harness = n.harness or "",
			model = n.model or "",
		}
		if type(n.uses) == "table" then
			one.uses = { skills = n.uses.skills or {}, connectors = n.uses.connectors or {} }
		end
		if type(n.action) == "table" then
			one.action = { server = n.action.server or "", tool = n.action.tool or "", args = non_empty(n.action.args) }
		end
		if type(n.device_id) == "string" and n.device_id ~= "" then
			one.deviceId = n.device_id
		end
		table.insert(nodes, one)
	end
	local edges = {}
	for _, e in w.edges or {} do
		table.insert(edges, { from = e.from, to = e.to, condition = e.condition, max_retries = e.max_retries })
	end
	return { version = w.version or 2, name = w.name or "", next_id = w.next_id or (#nodes + 1), nodes = nodes, edges = edges }
end

function M.flow(f: any): { [string]: any }
	return {
		id = f.id,
		botId = f.bot_id,
		workflow = M.workflow(f.workflow or {}),
		enabled = f.enabled ~= false,
		archived = if f.archived then true else nil,
		createdAt = M.iso(f.created),
		updatedAt = M.iso(f.updated),
	}
end

-- The person's answer to a held action (its ask's `action`): "approve"
-- (`args`: their edits, Edit's), "send_back" with `words`, or "dismiss".
-- Its digest is the one they were shown (`digest`: the whole arguments',
-- read with `heldArgs`, when they were shown those).
function M.resolve(ask: any, verdict: string, words: string?, args: any?, digest: string?): { [string]: any }
	local a = ask.action or {}
	local v: { [string]: any } = if verdict == "send_back"
		then { kind = "sendBack", words = words or "" }
		elseif verdict == "dismiss" then { kind = "dismiss" }
		else { kind = "approve" }
	return {
		op = "resolveAction",
		askId = ask.id,
		actionId = a.id,
		digest = digest or a.digest,
		verdict = v,
		args = if verdict == "approve" then args else nil,
	}
end

return M
