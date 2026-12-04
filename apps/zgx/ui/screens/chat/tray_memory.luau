-- Each chat's composer deck, remembered per chat: which tray is open, and which tab it showed last.

local M = {}

-- How many chats are remembered; past that the ones changed longest ago go first.
M.CAP = 200

export type Entry = { tab: string?, open: boolean?, n: number }
export type Memory = { [string]: Entry }

-- What a chat's deck comes back as: the open tray (nil when folded) and the tab it last showed.
-- A chat with nothing remembered comes back folded, with no tab of its own.
function M.recall(memory: Memory, chat: string?): (string?, string?)
	local e = if chat then memory[chat] else nil
	if not e then
		return nil, nil
	end
	return if e.open then e.tab else nil, e.tab
end

function M.trim(memory: Memory, cap: number): Memory
	local ids: { string } = {}
	for id in memory do
		table.insert(ids, id)
	end
	if #ids <= cap then
		return memory
	end
	table.sort(ids, function(a: string, b: string): boolean
		return memory[a].n > memory[b].n
	end)
	local out: Memory = {}
	for i = 1, cap do
		out[ids[i]] = memory[ids[i]]
	end
	return out
end

-- The memory with a chat's deck as it is now. Returns the same table when nothing changed.
function M.remember(memory: Memory, chat: string, open: string?, last: string?, cap: number?): Memory
	local tab = open or last
	local is_open = if open ~= nil then true else nil
	local e = memory[chat]
	if e and e.tab == tab and e.open == is_open then
		return memory
	end
	if e == nil and tab == nil then
		return memory
	end
	local out = table.clone(memory)
	if tab == nil then
		out[chat] = nil
		return out
	end
	local top = 0
	for _, x in memory do
		top = math.max(top, x.n)
	end
	out[chat] = { tab = tab, open = is_open, n = top + 1 }
	return M.trim(out, cap or M.CAP)
end

-- The memory without the chats that are gone: archived ones.
function M.prune(memory: Memory, archived: { { id: string } }): Memory
	local out = memory
	for _, c in archived do
		if out[c.id] then
			if out == memory then
				out = table.clone(memory)
			end
			out[c.id] = nil
		end
	end
	return out
end

-- Made on first bind, so the helpers above load where there is no `ui` (a test file).
local MEMORY: any = nil

export type Bind = {
	-- The chat the composer is on; nil for a new chat.
	chat: () -> string?,
	-- The deck's open tray and its last tab, which the composer draws.
	open: any,
	last: any,
	archived: (() -> { { id: string } })?,
}

-- Keeps the deck's open tray and last tab per chat: each chat's come back as it opens, and what
-- changes on it is remembered for it. The deck folds a remembered tray whose rows don't come.
function M.bind(c: Bind)
	MEMORY = MEMORY or ui.persist("chat_tray_by_chat", {} :: Memory)
	local shown: string? = nil
	ui.effect(function()
		local chat = c.chat()
		if chat == shown then
			return
		end
		shown = chat
		local open, last = M.recall(MEMORY:peek(), chat)
		ui.batch(function()
			c.last:set(last)
			c.open:set(open)
		end)
	end)
	ui.effect(function()
		local open, last = c.open:get(), c.last:get()
		local chat = c.chat()
		if chat == nil or chat ~= shown then
			return
		end
		local now = MEMORY:peek()
		local next = M.remember(now, chat, open, last)
		if next ~= now then
			MEMORY:set(next)
		end
	end)
	if c.archived then
		local archived = c.archived
		ui.effect(function()
			local list = archived()
			local now = MEMORY:peek()
			local next = M.prune(now, list)
			if next ~= now then
				MEMORY:set(next)
			end
		end)
	end
end

return M
