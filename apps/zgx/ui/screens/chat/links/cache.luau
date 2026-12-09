
local api = require("@app/screens/chat/links/api")
local files = require("@app/screens/files/api")

local M = {}

local FOUND_MS = 60000
local MISSING_MS = 5000
local MAX = 1500
local RETRY_MS = 400

type Entry = { r: api.Resolution, at: number, seen: string, root: string }

local entries: { [string]: Entry } = {}
local count = 0

local function key(ctx: any, raw: string, source: string): string
	return `{ctx.owner}\0{ctx.root or ""}\0{ctx.base_dir or ""}\0{ctx.doc}\0{source}\0{ctx.agent_key or ""}\0{raw}`
end

local function seen_of(root: string, reactive: boolean?): string
	if root == "" then
		return ""
	end
	local tail = ":" .. root
	local out = {}
	for k, n in (if reactive then files.events:get() else files.events:peek()) :: any do
		if string.sub(k, -#tail) == tail then
			table.insert(out, `{k}={n}`)
		end
	end
	table.sort(out)
	return table.concat(out, ",")
end

function M.get(ctx: any, raw: string, source: string): api.Resolution?
	local k = key(ctx, raw, source)
	local e = entries[k]
	if not e then
		return nil
	end
	local limit = if e.r.kind == "missing" then MISSING_MS else FOUND_MS
	if ui.now() - e.at > limit or e.seen ~= seen_of(ctx.root or "") then
		entries[k] = nil
		count -= 1
		return nil
	end
	return e.r
end

local function sweep()
	local now = ui.now()
	local seen: { [string]: string } = {}
	for k, e in entries do
		local current = seen[e.root]
		if current == nil then
			current = seen_of(e.root)
			seen[e.root] = current
		end
		local limit = if e.r.kind == "missing" then MISSING_MS else FOUND_MS
		if now - e.at > limit or e.seen ~= current then
			entries[k] = nil
			count -= 1
		end
	end
	local keep = MAX * 3 // 4
	if count <= keep then
		return
	end
	local order: { string } = {}
	for k in entries do
		table.insert(order, k)
	end
	table.sort(order, function(a: string, b: string): boolean
		return entries[a].at < entries[b].at
	end)
	for i = 1, count - keep do
		entries[order[i]] = nil
	end
	count = keep
end

function M.put(ctx: any, raw: string, source: string, r: api.Resolution)
	if r.pending then
		return
	end
	local k = key(ctx, raw, source)
	local root = ctx.root or ""
	if entries[k] == nil then
		count += 1
	end
	entries[k] = { r = r, at = ui.now(), seen = seen_of(root), root = root }
	if count > MAX then
		sweep()
	end
end

function M.clear(root: string?)
	if root == nil then
		table.clear(entries)
		count = 0
		return
	end
	for k, e in entries do
		if e.root == root then
			entries[k] = nil
			count -= 1
		end
	end
end

function M.epoch(ctx: any): string
	return seen_of(ctx.root or "", true)
end

function M.size(): number
	return count
end

local function ask(ctx: any, raw: string, source: string, ok: (api.Resolution) -> (), fail: ((message: string) -> ())?)
	api.resolve(ctx, { { id = "1", text = raw, source = source :: any } }):after(function(answers: any)
		local r: api.Resolution = if type(answers) == "table" and answers["1"] then answers["1"] else { kind = "not_link" }
		M.put(ctx, raw, source, r)
		ok(r)
	end, function(err: any)
		if fail then
			fail(if type(err) == "table" and err.message then tostring(err.message) else tostring(err))
		end
	end)
end

function M.resolve(ctx: any, raw: string, source: string, ok: (api.Resolution) -> (), fail: ((message: string) -> ())?)
	local hit = M.get(ctx, raw, source)
	if hit then
		ok(hit)
		return
	end
	ask(ctx, raw, source, function(r: api.Resolution)
		if not r.pending then
			ok(r)
			return
		end
		ui.after(RETRY_MS, function()
			ask(ctx, raw, source, ok, fail)
		end)
	end, fail)
end

return M
