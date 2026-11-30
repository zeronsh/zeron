-- The commands an agent ran above a reply (plan §5.1 `agent_cmds`, §5.5): the
-- host reads them for the folders the agent moved to (`cd apps/zgx`), where
-- a path written short (`src/chat.rs`) most likely is. Luau only hands them
-- over, oldest first: the `exec` rows of every message above the reply and
-- of the reply itself.
--
--   Agent.cmds(chat, messages, reply) -> { string }, key
--       `messages`: the chat's transcript as the page has it; `reply`: a
--       reply's id. The list, and a word that is the same for the same
--       list (what a cache keys by: the same words resolve differently
--       after another `cd`). Empty (`{}`, "") for a reply not in `messages`.
--
-- All of the reply's own tools count, not only those above the block a link
-- is in: a reply's words and its tools are asked as one (a link in a text
-- before the tool that moved the agent is then looked for there too; the
-- host's steps put the folder the agent moved to after the literal and
-- stripped ones, so a path that is where it was written still wins).
--
-- Worked out when asked and kept by (chat, reply, how many blocks and tools
-- it has, and whether it is still being written): a reply that grows is
-- worked out again, one settled is not. Each message's own commands are kept
-- by (chat, message, the same), so a long chat's replies each add up the
-- messages above them without reading them again.
--
-- What is sent is only what the host reads, and bounded: a command with no
-- `cd` in it can't move the agent and is left out; of the rest, the newest
-- MOST, each cut at CUT characters (a `cd` comes before what the command
-- goes on to do). A relative `cd` whose chain starts before those MOST is
-- therefore read from the folder the chat works in, not from where the
-- earlier ones had gone: it finds nothing there, and the search that follows
-- still can.
--
-- A long settled reply's blocks are the host's (src/chat.rs `set_aside`: its
-- row keeps `runs`, not `blocks` or `tools`): they are asked of it
-- (`chat.reply_blocks`, once per reply as it stands: as screens/chat/find
-- does), so the folders such a reply moved to are found too.

local M = {}

local MOST = 64
local CUT = 2000
-- Chats kept, each with the replies asked of it, at most: the oldest goes.
local KEEP_CHATS = 8
local KEEP_REPLIES = 256

local KEEP_MESSAGES = 1024

type Entry = { sig: string, cmds: { string }, key: string }
type Own = { sig: string, cmds: { string } }
type Chat = {
	replies: { [string]: Entry },
	count: number,
	hint: { [string]: number },
	own: { [string]: Own },
	own_count: number,
}

local kept: { [string]: Chat } = {}
local order: { string } = {}

-- The words of a command: a tool row's whole call, else its line. Only a
-- shell command counts (an MCP or other tool "Used" has no `cd`).
local function command_of(t: any): string?
	if type(t) ~= "table" or t.kind ~= "exec" or t.verb == "Used" then
		return nil
	end
	local text = if type(t.call) == "string" and t.call ~= "" then t.call else t.target
	if type(text) ~= "string" or not string.find(text, "cd", 1, true) then
		return nil
	end
	return if #text > CUT then string.sub(text, 1, CUT) else text
end

-- The tools of a block, and of the blocks inside a compact group.
local function from_blocks(blocks: any, into: { string }): number
	local tools = 0
	for _, b in blocks or {} do
		if type(b) == "table" then
			for _, t in b.tools or {} do
				tools += 1
				local c = command_of(t)
				if c then
					table.insert(into, c)
				end
			end
			if b.blocks then
				tools += from_blocks(b.blocks, into)
			end
		end
	end
	return tools
end

-- A set-aside reply's blocks, all of them, or nil when the host has none (a
-- test's host has no reply set aside: it replaces this).
function M.reply_blocks(id: string): any
	local ok, list = pcall(ui.call_sync, "chat.reply_blocks", id)
	return if ok and type(list) == "table" then list else nil
end

-- What a message holds as it stands, as a word: its blocks and tools, and
-- whether it is still being written; a set-aside reply's, its runs.
local function sig_of(m: any): string
	if type(m.runs) == "table" and m.blocks == nil and m.tools == nil then
		local last = m.runs[#m.runs]
		return `r:{#m.runs}:{if last then last.sum else ""}`
	end
	local blocks = if type(m.blocks) == "table" then #m.blocks else 0
	local tools = if type(m.tools) == "table" then #m.tools else 0
	return `{blocks}:{tools}:{if m.streaming then "w" else "s"}`
end

-- A message's own commands (`cd`-bearing, cut), oldest first.
local function of_message(held: Chat, m: any): { string }
	if type(m) ~= "table" or m.role ~= "assistant" or type(m.id) ~= "string" then
		return {}
	end
	local sig = sig_of(m)
	local own = held.own[m.id]
	if own and own.sig == sig then
		return own.cmds
	end
	local cmds: { string } = {}
	if type(m.runs) == "table" and m.blocks == nil and m.tools == nil then
		-- (Set aside by the host: its blocks are asked for, all of them.)
		local list = M.reply_blocks(m.id)
		if list then
			from_blocks(list, cmds)
		end
	elseif type(m.tools) == "table" then
		-- (`tools` says what its blocks hold, as the host builds the row; a
		-- row made of blocks alone has them there.)
		for _, t in m.tools do
			local c = command_of(t)
			if c then
				table.insert(cmds, c)
			end
		end
	else
		from_blocks(m.blocks, cmds)
	end
	if not own then
		held.own_count += 1
		if held.own_count > KEEP_MESSAGES then
			held.own = {}
			held.own_count = 1
		end
	end
	held.own[m.id] = { sig = sig, cmds = cmds }
	return cmds
end

-- A word for a list that is the same for the same list: two polynomial
-- hashes of its bytes (exact in a double: each step stays under 2^53) and
-- the length.
local function key_of(cmds: { string }): string
	local a, b = 7, 5381
	for _, c in cmds do
		for i = 1, #c do
			local byte = string.byte(c, i)
			a = (a * 31 + byte) % 4294967296
			b = (b * 131 + byte) % 4294967296
		end
		-- (Where one command ends.)
		a = (a * 31 + 10) % 4294967296
		b = (b * 131 + 10) % 4294967296
	end
	return string.format("%d:%08x%08x", #cmds, a, b)
end
M.key_of = key_of

local function chat_of(id: string): Chat
	local c = kept[id]
	if c then
		return c
	end
	if #order >= KEEP_CHATS then
		kept[table.remove(order, 1) :: string] = nil
	end
	c = { replies = {}, count = 0, hint = {}, own = {}, own_count = 0 }
	kept[id] = c
	table.insert(order, id)
	return c
end

-- Where `reply` is in `messages`, from where it was last (a transcript
-- grows at its end, so it rarely moves).
local function find(chat: Chat, messages: { any }, reply: string): number?
	local h = chat.hint[reply]
	local at = if h then messages[h] else nil
	if at and at.id == reply then
		return h
	end
	for i, m in messages do
		if m.id == reply then
			chat.hint[reply] = i
			return i
		end
	end
	return nil
end

function M.cmds(chat: string, messages: { any }, reply: string): ({ string }, string)
	local held = chat_of(chat)
	local i = find(held, messages, reply)
	if not i then
		return {}, ""
	end
	local m = messages[i]
	-- (How much of the reply there is, as it grows and when it settles.)
	local sig = `{i}:{sig_of(m)}`
	local entry = held.replies[reply]
	if entry and entry.sig == sig then
		return entry.cmds, entry.key
	end
	local cmds: { string } = {}
	for n = 1, i do
		for _, c in of_message(held, messages[n]) do
			table.insert(cmds, c)
		end
	end
	-- (The newest, still oldest first.)
	if #cmds > MOST then
		local newest: { string } = {}
		for n = #cmds - MOST + 1, #cmds do
			table.insert(newest, cmds[n])
		end
		cmds = newest
	end
	if not entry then
		held.count += 1
		if held.count > KEEP_REPLIES then
			held.replies = {}
			held.hint = {}
			held.count = 1
		end
	end
	local key = key_of(cmds)
	-- (The same commands as before: the same table, so what holds it on
	-- is not made again.)
	if entry and entry.key == key then
		entry.sig = sig
		return entry.cmds, entry.key
	end
	held.replies[reply] = { sig = sig, cmds = cmds, key = key }
	return cmds, key
end

-- Forgets what was kept (a look for tests).
function M.clear()
	table.clear(kept)
	table.clear(order)
end

return M
