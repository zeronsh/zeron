-- Inline code that may be a path (plan §5.4, §16.4 `code_links`): a reply's
-- inline codes are asked of the host in one batch, and only those it finds
-- are drawn as links (`self.state`, a file that isn't there, stay code).
--
--   Code.links(ctx, texts) -> promise   `:after(ok, fail)`: `ok({ [text] =
--       Resolution })` for each of `texts` (a `not_link` for what the host
--       says is no path, as it detects first: source "code"), from the
--       cache at once when all are known, else after one `links.resolve`
--       for the rest (a call carries at most 64 candidates: more words
--       than that go in more calls). `fail(message)` when the host can't
--       ("offline"): the words stay code.
--
-- What it resolves is the cache's, by the same key as a click on the code
-- (open.luau, source "code"), so a click on code found here asks nothing.

local Cache = require("@app/screens/chat/links/cache")
local api = require("@app/screens/chat/links/api")

local M = {}

-- The most candidates one `links.resolve` takes (§16.1).
local BATCH = 64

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

function M.links(ctx: any, texts: { string }): any
	-- Each distinct word once, by its trimmed text (the cache's key).
	local answers: { [string]: api.Resolution } = {}
	local ask: { api.Candidate } = {}
	local at: { [string]: number } = {}
	for _, text in texts do
		local raw = trimmed(text)
		if raw ~= "" and answers[text] == nil and at[text] == nil then
			local hit = Cache.get(ctx, raw, "code")
			if hit then
				answers[text] = hit
			else
				table.insert(ask, { id = tostring(#ask + 1), text = raw, source = "code" })
				at[text] = #ask
			end
		end
	end
	if #ask == 0 then
		return kept(answers)
	end
	local words: { string } = {}
	for text, i in at do
		words[i] = text
	end
	return {
		after = function(_self: any, ok: (any) -> (), fail: ((message: string) -> ())?)
			local calls = (#ask + BATCH - 1) // BATCH
			local waiting = calls
			local failed = false
			for n = 1, calls do
				local batch: { api.Candidate } = {}
				local ids: { string } = {}
				for i = (n - 1) * BATCH + 1, math.min(n * BATCH, #ask) do
					local c = ask[i]
					table.insert(ids, c.id)
					table.insert(batch, { id = c.id, text = c.text, source = c.source })
				end
				api.resolve(ctx, batch):after(function(got: any)
					if failed then
						return
					end
					for _, id in ids do
						local i = tonumber(id) :: number
						local r: api.Resolution = if type(got) == "table" and got[id] then got[id] else { kind = "not_link" }
						Cache.put(ctx, ask[i].text, "code", r)
						answers[words[i]] = r
					end
					waiting -= 1
					if waiting == 0 then
						ok(answers)
					end
				end, function(err: any)
					if failed then
						return
					end
					failed = true
					if fail then
						fail(if type(err) == "table" and err.message then tostring(err.message) else tostring(err))
					end
				end)
			end
		end,
	}
end

return M
