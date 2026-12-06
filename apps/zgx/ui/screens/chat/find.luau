-- Find in a chat (⌘F on the chat page): a bar over the conversation, the editor's (ds/code_editor's find row): a field with its tally, ↑ and ↓, and Close.

local ds = require("@ds")
local MarkdownFind = require("@ds/markdown_find")
local store = require("@app/screens/chat/store")
local route = require("@app/screens/shell/route")
local sizes = require("@ds/sizes")

export type Match = { key: string, block: number, k: number, row: number }

local function sources(m: any): { { key: string, text: string, breaks: boolean? } }
	if m.role == "user" then
		return { { key = `{m.id}:u`, text = m.text or "", breaks = true } }
	end
	if m.role ~= "assistant" then
		return {}
	end
	local blocks = m.blocks
	if blocks == nil and m.runs ~= nil then
		local ok, list = pcall(ui.call_sync, "chat.reply_blocks", m.id)
		blocks = if ok and type(list) == "table" then list else {}
	end
	if blocks then
		local out = {}
		for _, b in blocks do
			if b.kind == "text" and b.text then
				table.insert(out, { key = `{m.id}:{b.id}`, text = b.text })
			end
		end
		return out
	end
	return { { key = `{m.id}:r`, text = m.text or "" } }
end

local function bind(name: string, messages: any, can_open: () -> boolean, bar_id: string): any
	local M: any = {}


	M.shown = ui.shared(`{name}.shown`, false)
	M.query = ui.shared(`{name}.query`, "")
	M.at = ui.shared(`{name}.at`, 0)
	local focus = ui.shared(`{name}.focus`, 0)

	local parsed: { [string]: { text: string, blocks: { MarkdownBlock } } } = {}
	local function blocks_of(key: string, text: string, breaks: boolean?): { MarkdownBlock }
		local hit = parsed[key]
		if hit and hit.text == text then
			return hit.blocks
		end
		local list = MarkdownFind.parse(text, breaks)
		parsed[key] = { text = text, blocks = list }
		return list
	end

	M.matches = ui.computed(function(): { Match }
		local out: { Match } = {}
		local q = string.lower(M.query:get())
		if not M.shown:get() or q == "" then
			return out
		end
		for row = 1, messages:len() do
			local m = messages:at(row)
			for _, src in sources(m) do
				for n, b in blocks_of(src.key, src.text, src.breaks) do
					for k = 1, MarkdownFind.count(b, q) do
						table.insert(out, { key = src.key, block = n, k = k, row = row })
					end
				end
			end
		end
		return out
	end)

	ui.effect(function()
		local list = M.matches:get()
		local at = M.at:peek()
		if #list == 0 then
			if at ~= 0 then
				M.at:set(0)
			end
		elseif at < 1 or at > #list then
			M.at:set(#list)
		end
	end)
	local last_query = M.query:peek()
	ui.effect(function()
		local q = M.query:get()
		if q ~= last_query then
			last_query = q
			local n = #M.matches:peek()
			M.at:set(n)
		end
	end)

	function M.current(): Match?
		local at = M.at:get()
		return M.matches:get()[at]
	end

	function M.step(by: number)
		local n = #M.matches:peek()
		if n == 0 then
			return
		end
		local at = M.at:peek()
		M.at:set((at - 1 + by) % n + 1)
	end

	function M.open(): boolean
		if not can_open() then
			return false
		end
		M.shown:set(true)
		focus:set(focus:peek() + 1)
		return true
	end

	function M.close()
		M.shown:set(false)
	end

	function M.marks(): any
		return {
			query = function(): string
				return if M.shown:get() then M.query:get() else ""
			end,
			current = function(): Match?
				return if M.shown:get() then M.current() else nil
			end,
		}
	end

	local function none(): boolean
		return #M.matches:get() == 0
	end

	-- The bar, over the conversation's top end: shown while open.
	function M.Bar(): Node
		local input = ui.ref()
		ui.effect(function()
			if focus:get() > 0 and M.shown:peek() then
				ui.after(0, function()
					local el = input:peek()
					if el then
						el:focus()
					end
				end)
			end
		end)
		return ui.show(
			function(): boolean
				return M.shown:get()
			end,
			ds.FindBar {
				id = bar_id,
				label = ui.t("chat.find.toolbar"),
				query = M.query,
				input_ref = input,
				tally = function(): string
					return ds.FindBarTally { query = M.query:get(), count = #M.matches:get(), current = M.at:get() }
				end,
				none = none,
				on_step = M.step,
				on_close = M.close,
				placement = "float",
				box = { top = ui.theme.get("space.2") :: number, right = ui.theme.get("space.4") :: number, w = sizes.FIND_BAR },
			}
		)
	end

	return M
end

local M = bind("chat.find", store.messages, function(): boolean
	return route.session:peek() ~= nil
end, "chat-find")
M.bind = bind

return M
