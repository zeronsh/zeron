-- What the composer's `/` and `$` offer: the agent's slash commands and skills for where it works (a chat's folder, or a new chat's project, on its device), as Ze

local M = {}

export type Row = { kind: "command" | "skill", name: string, label: string, detail: string, link: string }
-- (`failed`: the list that couldn't be had, "commands" or "skills", or
-- "both"; said in the menu, as Zeron's says it.)
export type Catalog = { state: "loading" | "ready" | "failed", rows: { Row }, failed: string? }
export type Target = { chat: string?, space: string?, device: string?, path: string? }

local CATALOGS = ui.state("chat_invocations", {} :: { [string]: Catalog })
local PICKS = ui.state("chat_invocation_picks", {} :: { [string]: string })

M.read = function(harness: string, target: Target): any
	return ui.call("chat.invocations", { harness = harness, target = target })
end

function M.key(harness: string?, target: Target?): string?
	if not harness or not target then
		return nil
	end
	local place = target.chat or target.space or target.path
	if not place then
		return nil
	end
	return `{harness}|{target.device or "here"}|{place}`
end

local function put(key: string, catalog: Catalog)
	local now = table.clone(CATALOGS:peek())
	now[key] = catalog
	CATALOGS:set(now)
end

function M.load(harness: string, target: Target)
	local key = M.key(harness, target)
	if not key then
		return
	end
	local was = CATALOGS:peek()[key]
	if was and was.state == "loading" then
		return
	end
	-- (Read again, a failure said before is said again only if it is again.)
	put(key, { state = "loading", rows = if was then was.rows else {} })
	local ok, promise = pcall(M.read, harness, target)
	if not ok or not promise then
		put(key, { state = "failed", rows = if was then was.rows else {}, failed = "both" })
		return
	end
	promise:after(function(got: any)
		local rows = if type(got) == "table" and type(got.rows) == "table" then got.rows else {}
		local failed = if type(got) == "table" and type(got.failed) == "string" then got.failed else nil
		put(key, { state = "ready", rows = rows, failed = failed })
	end, function()
		put(key, { state = "failed", rows = if was then was.rows else {}, failed = "both" })
	end)
end

function M.skill_of(link: string, harness: string?, target: Target?): string?
	local name = string.match(link, "/skills/([^/]+)/SKILL%.md$")
	if not name then
		return nil
	end
	local key = M.key(harness, target)
	if not key or not harness or not target then
		return nil
	end
	local catalog = CATALOGS:get()[key]
	if catalog == nil then
		local h, t = harness, target
		ui.after(0, function()
			if CATALOGS:peek()[key] == nil then
				M.load(h, t)
			end
		end)
		return nil
	end
	for _, r in catalog.rows do
		if r.kind == "skill" and r.name == name then
			return r.name
		end
	end
	return nil
end

function M.catalog(key: string?): Catalog?
	if not key then
		return nil
	end
	return CATALOGS:get()[key]
end

function M.items(catalog: Catalog?, kind: "command" | "skill"): { any }?
	if not catalog or (catalog.state == "loading" and #catalog.rows == 0) then
		return nil
	end
	local out = {}
	for _, r in catalog.rows do
		if r.kind == kind then
			table.insert(out, {
				value = r.name,
				label = r.label,
				detail = if r.detail ~= "" then r.detail else nil,
				icon = if kind == "skill" then "magic-stick" else "command",
				link = r.link,
			})
		end
	end
	return out
end

-- Why a kind's list couldn't be had, in words, or nil when it came.
function M.failed(catalog: Catalog?, kind: "command" | "skill"): string?
	local failed = catalog and catalog.failed
	if failed == "both" or failed == `{kind}s` then
		return ui.t(if kind == "command" then "chat.invocations.couldnt_list" else "chat.invocations.couldnt_list_skills"):get()
	end
	return nil
end

-- A row picked (the composer's `on_mention`: the item, then the trigger it
-- was typed at): its token in the draft stands for its reference from now
-- on.
-- (`token`: what it is in the draft, when that isn't the trigger and its
-- value: a file's shortest name.)
function M.remember(item: any, trigger: string, token: string?)
	if type(item) ~= "table" or type(item.link) ~= "string" or type(item.value) ~= "string" then
		return
	end
	local now = table.clone(PICKS:peek())
	now[token or (trigger .. item.value)] = item.link
	PICKS:set(now)
end

local BEFORE = "[%s%(%[{>]"
local NAME = "[%w%./_:%-]"

function M.encode(text: string): string
	local picks = PICKS:peek()
	local tokens: { string } = {}
	for token in picks do
		table.insert(tokens, token)
	end
	table.sort(tokens, function(a: string, b: string): boolean
		return #a > #b
	end)
	for _, token in tokens do
		local link = picks[token]
		local out = {}
		local at = 1
		while true do
			local s, found = string.find(text, token, at, true)
			if not s or not found then
				break
			end
			local e: number = found
			local prev = if s > 1 then string.sub(text, s - 1, s - 1) else ""
			local next_char = string.sub(text, e + 1, e + 1)
			local labelled = prev == "[" and string.sub(text, e + 1, e + 2) == "]("
			if not labelled and (prev == "" or string.match(prev, BEFORE)) and (next_char == "" or not string.match(next_char, NAME)) then
				table.insert(out, string.sub(text, at, s - 1))
				table.insert(out, link)
			else
				table.insert(out, string.sub(text, at, e))
			end
			at = e + 1
		end
		table.insert(out, string.sub(text, at))
		text = table.concat(out)
	end
	return text
end

function M.forget()
	CATALOGS:set({})
	PICKS:set({})
end

return M
