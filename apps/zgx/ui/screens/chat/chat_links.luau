-- Another Zeron chat mentioned in a message (crates/proto chat_mentions.rs): `[title](zeron-chat:<id>)`, its title on one line with its brackets, backslashes and

local M = {}

function M.valid(id: string): boolean
	return #id > 0 and #id <= 128 and string.match(id, "^[%w_%-]+$") ~= nil
end

function M.title(title: string?): string
	local t = string.match((string.gsub(title or "", "%s+", " ")), "^%s*(.-)%s*$") or ""
	return if t ~= "" then t else ui.t("chat.chat_links.untitled"):get()
end

-- The chat a link opens, by its id: a mention (`zeron-chat:<id>`) or the
-- link a chat's Copy link puts on the clipboard
-- (`zeron://open/chat/<id>?workspace=…`, crates/notify links.rs), pasted
-- into a message or written by an agent. nil for anything else.
function M.id_of(target: string): string?
	local id = string.match(target, "^zeron%-chat:([%w_%-]+)$")
		or string.match(target, "^zeron://open/chat/([%w_%-]+)$")
		or string.match(target, "^zeron://open/chat/([%w_%-]+)[?#]")
	if id and M.valid(id) then
		return id
	end
	return nil
end

function M.listed(id: string): { title: string }? | false
	-- (Read as the page needs it: a test of the words alone has no `ui`.)
	local sessions = require("@account/sessions")
	local now = sessions.now:get()
	if now.state ~= "ready" then
		return false
	end
	for _, c in now.chats do
		if c.id == id then
			return { title = c.title }
		end
	end
	for _, c in now.archived or {} do
		if c.id == id then
			return { title = c.title }
		end
	end
	-- (A subagent's or a side chat, under the chat it belongs to.)
	for _, children in now.children or {} do
		for _, c in children do
			if c.id == id then
				return { title = c.title }
			end
		end
	end
	return nil
end

-- The chat a link names as its chip knows it: `id_of`'s, or an id the
-- link wrote percent-encoded (`zeron-chat:%73%31`, which the host decodes
-- to open it).
function M.chip_id(target: string): string?
	local id = M.id_of(target)
	if id then
		return id
	end
	local raw = string.match(target, "^zeron%-chat:([%w_%-%%]+)$")
		or string.match(target, "^zeron://open/chat/([%w_%-%%]+)$")
		or string.match(target, "^zeron://open/chat/([%w_%-%%]+)[?#]")
	if not raw or not string.find(raw, "%", 1, true) then
		return nil
	end
	local bad = false
	local decoded = string.gsub(raw, "%%(%x%x)", function(h: string): string
		return string.char(tonumber(h, 16) :: number)
	end)
	if string.find(decoded, "%", 1, true) then
		bad = true
	end
	if bad or not M.valid(decoded) then
		return nil
	end
	return decoded
end

function M.link(title: string?, id: string): string?
	if not M.valid(id) then
		return nil
	end
	local label = string.gsub(M.title(title), "[\\%[%]`]", function(c: string): string
		return "\\" .. c
	end)
	return `[{label}](zeron-chat:{id})`
end

return M
