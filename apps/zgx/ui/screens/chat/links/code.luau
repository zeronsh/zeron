
local Cache = require("@app/screens/chat/links/cache")
local api = require("@app/screens/chat/links/api")

local M = {}

local BATCH = 64
local RETRY_MS = 400

type Waiter = {
	mine: { [string]: string },
	answers: { [string]: api.Resolution },
	ok: (any) -> (),
	fail: ((message: string) -> ())?,
}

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
	local key = `{ctx.owner}\0{ctx.device or ""}\0{ctx.root or ""}\0{ctx.base_dir or ""}\0{ctx.doc}\0{ctx.agent_key or ""}`
	local batch = open[key]
	if batch then
		return batch
	end
	local made: Batch = { ctx = ctx, key = key, raws = {}, has = {}, waiters = {}, results = {}, message = "", done = false }
	open[key] = made
	ui.after(0, function()
		send(made)
	end)
	return made
end

function M.links(ctx: any, texts: { string }): any
	local answers: { [string]: api.Resolution } = {}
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
