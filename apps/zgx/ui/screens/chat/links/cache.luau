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
--
-- Key: owner, root, base_dir, raw (the plan's) and, for what they decide,
-- the document kind and the source: the same words resolve differently as
-- code, as a link and in a preview.
--
-- An entry goes stale when its root's folder has a new frame in
-- `files.events` (the Files pane watches the folder the chat works in; the
-- key it is told by is `<device or "here">:<root>`), and with time, for a
-- folder nobody watches: a file the agent made a moment ago must not stay
-- "missing" (a few seconds), nor one removed stay found (a minute).

local api = require("@app/screens/chat/links/api")
local files = require("@app/screens/files/api")

local M = {}

local FOUND_MS = 60000
local MISSING_MS = 5000

type Entry = { r: api.Resolution, at: number, seen: string }

local entries: { [string]: Entry } = {}

local function key(ctx: any, raw: string, source: string): string
	return `{ctx.owner}\0{ctx.root or ""}\0{ctx.base_dir or ""}\0{ctx.doc}\0{source}\0{raw}`
end

-- The frame counts of every watched folder that is `root`, whichever way
-- its device is named, as one word.
local function seen_of(root: string): string
	if root == "" then
		return ""
	end
	local tail = ":" .. root
	local out = {}
	for k, n in files.events:peek() :: any do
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
	local limit = if e.r.kind == "missing" or e.r.kind == "not_link" then MISSING_MS else FOUND_MS
	if ui.now() - e.at > limit or e.seen ~= seen_of(ctx.root or "") then
		entries[k] = nil
		return nil
	end
	return e.r
end

function M.put(ctx: any, raw: string, source: string, r: api.Resolution)
	entries[key(ctx, raw, source)] = { r = r, at = ui.now(), seen = seen_of(ctx.root or "") }
end

function M.clear(root: string?)
	if root == nil then
		table.clear(entries)
		return
	end
	-- (A key holds the owner, then the root.)
	local want = `\0{root}\0`
	for k in entries do
		if string.find(k, want, 1, true) then
			entries[k] = nil
		end
	end
end

function M.resolve(ctx: any, raw: string, source: string, ok: (api.Resolution) -> (), fail: ((message: string) -> ())?)
	local hit = M.get(ctx, raw, source)
	if hit then
		ok(hit)
		return
	end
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

return M
