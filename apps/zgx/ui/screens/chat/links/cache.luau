-- What links resolved to, kept so that a link clicked again (or an inline
-- code seen again on scrolling back) isn't looked up again (plan §5.3).
--
--   Cache.get(ctx, raw, source)          Resolution, or nil
--   Cache.put(ctx, raw, source, r)
--   Cache.resolve(ctx, raw, source, ok, fail?)   `ok(Resolution)` at once
--                                        from the cache, else after one
--                                        `links.resolve`; `fail(message)`
--                                        when the host can't ("offline")
--   Cache.clear(root?)                   a root's entries (all without one)
--   Cache.epoch(ctx)                     a word that changes when the frames of
--                                        ctx's folder do (read as a state: a
--                                        view reads it to build again)
--
-- Key: owner, root, base_dir, raw (the plan's) and, for what they decide,
-- the document kind and the source: the same words resolve differently as
-- code, as a link and in a preview. And the commands above the reply
-- (`ctx.agent_key`): after another `cd` the same words are elsewhere.
--
-- What isn't known yet isn't kept: a `pending` answer (the host's index of
-- the folder is still being built, so it can't say a file is missing) is
-- never put, and `Cache.resolve` asks again once, after RETRY_MS; the next
-- hover or click asks anew. Still pending then, it is handed on as it is
-- (`kind = "missing"`, `pending = true`): the caller says the index is
-- building, not that the file isn't there.
--
-- An entry goes stale when its root's folder has a new frame in
-- `files.events` (the Files pane watches the folder the chat works in; the
-- key it is told by is `<device or "here">:<root>`), and with time, for a
-- folder nobody watches: a file the agent made a moment ago must not stay
-- "missing" (a few seconds), nor one removed stay found (a minute). What
-- isn't a link at all (`not_link`: decided by its words alone, as `self.state`
-- in code is) lives as long as a found one.
--
-- Every inline code of every reply seen lands here (as source "code", plan
-- §5.4), so it holds at most MAX entries: past that, a put drops what is
-- stale (its folder has had frames, or its time is out), then the oldest
-- quarter.

local api = require("@app/screens/chat/links/api")
local files = require("@app/screens/files/api")

local M = {}

local FOUND_MS = 60000
local MISSING_MS = 5000
local MAX = 1500
-- How long before a pending answer is asked again: the host's index doesn't
-- wait for a call (a call at once still finds it building).
local RETRY_MS = 400

type Entry = { r: api.Resolution, at: number, seen: string, root: string }

local entries: { [string]: Entry } = {}
local count = 0

local function key(ctx: any, raw: string, source: string): string
	return `{ctx.owner}\0{ctx.root or ""}\0{ctx.base_dir or ""}\0{ctx.doc}\0{source}\0{ctx.agent_key or ""}\0{raw}`
end

-- The frame counts of every watched folder that is `root`, whichever way
-- its device is named, as one word.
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

-- Drops what is stale, then, if more than three quarters of MAX are still
-- here, the oldest of them down to that.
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
	-- (Not known yet: not kept.)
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

-- What a view reads to know that what it resolved may be out of date: the
-- frames its folder has had (a state read: it changes with them).
function M.epoch(ctx: any): string
	return seen_of(ctx.root or "", true)
end

-- How many entries it holds (a look, for tests).
function M.size(): number
	return count
end

-- The host's answer for one text: `ok(Resolution)` (kept, unless pending),
-- or `fail(message)`.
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
		-- (Its folder's index is being built: once more, a moment on.)
		ui.after(RETRY_MS, function()
			ask(ctx, raw, source, ok, fail)
		end)
	end, fail)
end

return M
