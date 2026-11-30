-- Inline code that may be a path (plan §5.4, §16.4 `code_links`): a reply's
-- inline codes are asked of the host in one batch, and only those it finds
-- are drawn as links (`self.state`, a file that isn't there, stay code).
--
--   Code.links(ctx, texts) -> promise   `:after(ok, fail)`: `ok({ [text] =
--       Resolution })` for each of `texts` (a `not_link` for what the host
--       says is no path, as it detects first: source "code"), from the
--       cache at once when all are known, else after the frame's one
--       `links.resolve` for what the cache doesn't know. `fail(message)`
--       when the host can't ("offline") for any of them: the words stay
--       code.
--
-- The words of every call in one frame with one context (the text blocks of
-- a reply, built together, each asking for its own) go in the same batch
-- (a reply of text, tools, text is one `links.resolve`; one carries at most
-- 64 candidates, so more words than that go in more calls), and each caller
-- gets its own words' answers. A call that fails doesn't take the answers
-- of the others with it: a caller whose words all came back gets them, one
-- whose words only partly did gets those, one with none gets `fail`.
--
-- What it resolves is the cache's, by the same key as a click on the code
-- (open.luau, source "code"), so a click on code found here asks nothing.
--
-- Words the host couldn't judge yet (`pending`: the folder's index is being
-- built) are asked once more after RETRY_MS, before the batch answers; one
-- still pending stays code (it is never kept: cache.luau), until the
-- folder's frames change (the epoch: ds/markdown asks its code again) or its
-- paragraph is built again (scrolled back to).

local Cache = require("@app/screens/chat/links/cache")
local api = require("@app/screens/chat/links/api")

local M = {}

-- The most candidates one `links.resolve` takes (§16.1).
local BATCH = 64
-- How long before a word the host couldn't judge yet is asked again.
local RETRY_MS = 400

type Waiter = {
	-- Each of its words by what is asked (its trimmed text).
	mine: { [string]: string },
	answers: { [string]: api.Resolution },
	ok: (any) -> (),
	fail: ((message: string) -> ())?,
}

-- The frame's words for one context: `results` by trimmed text, `false` for
-- one whose call failed.
type Batch = {
	ctx: any,
	key: string,
	raws: { string },
	has: { [string]: boolean },
	waiters: { Waiter },
	results: { [string]: api.Resolution | boolean },
	message: string,
	done: boolean,
}

local open: { [string]: Batch } = {}

local function trimmed(text: string): string
	return string.match(text, "^%s*(.-)%s*$") or text
end

-- A promise already kept.
local function kept(answers: { [string]: api.Resolution }): any
	return {
		after = function(_self: any, ok: (any) -> (), _fail: any)
			ok(answers)
		end,
	}
end

local function deliver(batch: Batch, w: Waiter)
	local missed = 0
	for text, raw in w.mine do
		local r = batch.results[raw]
		if type(r) == "table" then
			w.answers[text] = r
		else
			missed += 1
		end
	end
	if missed > 0 and next(w.answers) == nil then
		if w.fail then
			w.fail(batch.message)
		end
		return
	end
	w.ok(w.answers)
end

-- One `links.resolve` of `raws` (each source "code"): `done()` once all
-- are in `batch.results`. The ones still pending after the first ask are
-- asked again once, after RETRY_MS.
local function call(batch: Batch, raws: { string }, retry: boolean, done: () -> ())
	local candidates: { api.Candidate } = {}
	for i, raw in raws do
		table.insert(candidates, { id = tostring(i), text = raw, source = "code" })
	end
	api.resolve(batch.ctx, candidates):after(function(got: any)
		local again: { string } = {}
		for i, raw in raws do
			local r: api.Resolution = if type(got) == "table" and got[tostring(i)] then got[tostring(i)] else { kind = "not_link" }
			Cache.put(batch.ctx, raw, "code", r)
			batch.results[raw] = r
			if r.pending then
				table.insert(again, raw)
			end
		end
		if #again > 0 and not retry then
			ui.after(RETRY_MS, function()
				call(batch, again, true, done)
			end)
			return
		end
		done()
	end, function(err: any)
		for _, raw in raws do
			batch.results[raw] = false
		end
		batch.message = if type(err) == "table" and err.message then tostring(err.message) else tostring(err)
		done()
	end)
end

local function send(batch: Batch)
	if open[batch.key] == batch then
		open[batch.key] = nil
	end
	local calls = (#batch.raws + BATCH - 1) // BATCH
	local waiting = calls
	local function finished()
		waiting -= 1
		if waiting > 0 then
			return
		end
		batch.done = true
		for _, w in batch.waiters do
			deliver(batch, w)
		end
	end
	for n = 1, calls do
		local raws: { string } = {}
		for i = (n - 1) * BATCH + 1, math.min(n * BATCH, #batch.raws) do
			table.insert(raws, batch.raws[i])
		end
		call(batch, raws, false, finished)
	end
end

local function batch_of(ctx: any): Batch
	-- (The commands above a reply too: its words are asked with them.)
	local key = `{ctx.owner}\0{ctx.device or ""}\0{ctx.root or ""}\0{ctx.base_dir or ""}\0{ctx.doc}\0{ctx.agent_key or ""}`
	local batch = open[key]
	if batch then
		return batch
	end
	local made: Batch = { ctx = ctx, key = key, raws = {}, has = {}, waiters = {}, results = {}, message = "", done = false }
	open[key] = made
	-- (After the frame's other asks have joined it.)
	ui.after(0, function()
		send(made)
	end)
	return made
end

function M.links(ctx: any, texts: { string }): any
	local answers: { [string]: api.Resolution } = {}
	-- Each distinct word once: those the cache doesn't know, by their
	-- trimmed text (the cache's key).
	local mine: { [string]: string } = {}
	for _, text in texts do
		local raw = trimmed(text)
		if raw ~= "" and answers[text] == nil and mine[text] == nil then
			local hit = Cache.get(ctx, raw, "code")
			if hit then
				answers[text] = hit
			else
				mine[text] = raw
			end
		end
	end
	if next(mine) == nil then
		return kept(answers)
	end
	local batch = batch_of(ctx)
	for _, text in texts do
		local raw = mine[text]
		if raw and not batch.has[raw] then
			batch.has[raw] = true
			table.insert(batch.raws, raw)
		end
	end
	return {
		after = function(_self: any, ok: (any) -> (), fail: ((message: string) -> ())?)
			local w: Waiter = { mine = mine, answers = answers, ok = ok, fail = fail }
			if batch.done then
				deliver(batch, w)
			else
				table.insert(batch.waiters, w)
			end
		end,
	}
end

return M
