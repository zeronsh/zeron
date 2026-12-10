-- What a chat's composer offers as `@`, `/` and `$` are typed, for whichever
-- composer shows that chat (the chat page's, a side chat's): the files of where
-- it works, the agent's commands and skills, then Zeron's own.
--
--   local c = Completions.bind { key, text, agent, target, files, in_chat, run }
--   ds.Composer { mentions = c.lists, on_mention = c.on_mention,
--     mention_enabled = c.enabled, mention_empty = c.empty,
--     mention_failed = c.failed }
--   c.command_of(draft)   the Zeron command a whole draft is, if any
--
-- `key` names what it keeps (so a reload reads nothing again), `text` is the
-- draft, `agent` the harness its model runs on, `target` where its commands and
-- skills are read (`{ chat, device }`, or a new chat's `{ space, device }`),
-- `files` where `@` searches, `in_chat` whether the chat is made yet, and `run`
-- runs one of Zeron's commands.

local files = require("@app/screens/files/api")
local sessions = require("@account/sessions")
local Carried = require("@app/screens/chat/carried")
local ChatLinks = require("@app/screens/chat/chat_links")
local locale = require("@ds/locale")
local route = require("@app/screens/shell/route")
local mentions = require("@ds/composer_mentions")
local Draft = require("@ds/draft_text")
local prefs = require("@app/screens/settings/prefs")
local Invocations = require("@app/screens/chat/invocations")
local store = require("@app/screens/chat/store")
local ZeronCommands = require("@app/screens/chat/zeron_commands")

local M = {}

function M.agent_of(chosen: string?, session: any): string?
	if chosen then
		local cat = store.catalog:get()
		for _, m in (if cat then cat.models else nil) or {} do
			if m.value == chosen then
				return m.harness
			end
		end
	end
	if type(session) == "table" and type(session.agent) == "string" and session.agent ~= "" then
		return session.agent
	end
	return nil
end

export type Bind = {
	key: string,
	text: State<string>,
	agent: () -> string?,
	target: () -> Invocations.Target?,
	files: () -> any?,
	in_chat: () -> boolean,
	run: (name: string) -> (),
	cargo: (() -> { any })?,
	chat: (() -> string?)?,
}

local SECTIONS = {
	{ id = "files", key = "chat.composer.mention_sections.files" },
	{ id = "chats", key = "chat.composer.mention_sections.chats" },
	{ id = "attachments", key = "chat.composer.mention_sections.attachments" },
}

local function word(name: string): string
	local w = string.gsub(string.gsub(name, "[^%w%._:%-]+", "-"), "^%-+", "")
	w = string.gsub(w, "%-+$", "")
	return if w ~= "" then w else "item"
end

function M.bind(b: Bind): { [string]: any }
	local sources = ui.state(`{b.key}_mentions`, { ["/"] = {}, ["$"] = {} } :: any)
	-- Whether the last search failed (said in the list, not "No files").
	local search_failed = ui.state(`{b.key}_mention_search_failed`, false)
	local function invocation_key(): string?
		return Invocations.key(b.agent(), b.target())
	end
	local function chats(): { any }
		local here = if b.chat then b.chat() else nil
		local now = sessions.now:get()
		if type(now) ~= "table" then
			return {}
		end
		local names: { [string]: string } = {}
		for _, p in now.projects or {} do
			if type(p) == "table" and type(p.id) == "string" and type(p.name) == "string" then
				names[p.id] = p.name
			end
		end
		local out = {}
		for _, c in now.chats or {} do
			if type(c) == "table" and c.id ~= here and ChatLinks.valid(c.id) then
				local title = ChatLinks.title(c.title)
				table.insert(out, {
					section = "chats",
					value = word(title),
					label = title,
					side = if type(c.updated) == "number" then locale.ago_short(os.time() - c.updated) else nil,
					detail = if c.project then names[c.project] else nil,
					tile = if c.project and names[c.project]
						then (function(): any
							local l: any = route.look(c.project) or { hue = route.hue(c.project) }
							return { label = names[c.project], hue = l.hue, src = l.src, emoji = l.emoji, project = c.project }
						end)()
						else nil,
					icon = "side-chat",
					link = ChatLinks.link(title, c.id),
				})
			end
		end
		return out
	end
	local function attachments(): { any }
		local out = {}
		local carried: { any } = (if b.cargo then b.cargo() else nil) or {}
		for _, item in carried do
			local name = Carried.label(item)
			local link = Carried.mention(item)
			if name and link then
				local what, icon = Carried.kind(item)
				local chip_name = Carried.mention_name(item) or name
				table.insert(out, {
					section = "attachments",
					value = word(name),
					label = name,
					chip_label = chip_name,
					detail = ui.t(`chat.composer.attachment_kind.{what}`):get(),
					icon = icon,
					file_icon = if what == "file" then name else nil,
					link = link,
					cargo_id = item.id,
					mention = item.mention,
					attachment_kind = what,
				})
			end
		end
		return out
	end
	local at_typed = ui.computed(function(): boolean
		return Draft.holds(b.text, "@")
	end)
	local lists = ui.computed(function(): any
		local base = sources:get()
		local given = if type(base) == "table" then table.clone(base) else { ["/"] = {}, ["$"] = {} }
		local at = {}
		for _, f in given["@"] or {} do
			local item = table.clone(f)
			item.section = "files"
			table.insert(at, item)
		end
		if at_typed:get() then
			for _, c in chats() do
				table.insert(at, c)
			end
		end
		for _, a in attachments() do
			table.insert(at, a)
		end
		given["@"] = at
		local catalog = Invocations.catalog(invocation_key())
		given["/"] = Invocations.items(catalog, "command")
		given["$"] = Invocations.items(catalog, "skill")
		if b.agent() == nil then
			given["/"] = {}
		elseif given["/"] == nil then
			return given
		end
		local slash = table.clone(given["/"] or {})
		local taken: { [string]: boolean } = {}
		for _, c in slash do
			taken[c.value] = true
		end
		if not prefs.completion(b.agent()).separate then
			for _, skill in given["$"] or {} do
				table.insert(slash, skill)
			end
		end
		for _, row in ZeronCommands.rows(taken, b.in_chat()) do
			table.insert(slash, row)
		end
		given["/"] = slash
		return given
	end)
	local invocations_open = ui.state(`{b.key}_invocations_open`, nil :: string?)
	ui.effect(function()
		local t = Draft.end_token(b.text)
		local wanted = t ~= nil and (t.trigger == "/" or (t.trigger == "$" and prefs.completion(b.agent()).dollar))
		local key = if wanted then invocation_key() else nil
		if key == invocations_open:peek() then
			return
		end
		invocations_open:set(key)
		local harness, target = b.agent(), b.target()
		if key and harness and target then
			Invocations.load(harness, target)
		end
	end)
	-- What was last searched for, and the last search to answer: kept, so a
	-- reload doesn't search again. (One asked and cut off by a reload never
	-- answers: `pending_key`, this load's own, lets it be asked again.)
	-- (`search_gen`: a newer draft's search makes an older one's answer
	-- stale, dropped when it comes.)
	local searched = ui.state(`{b.key}_mention_searched`, nil :: string?)
	local answered = ui.state(`{b.key}_mention_answered`, nil :: string?)
	local search_gen = 0
	local pending_key: string? = nil
	-- The search the draft's `@` calls for, if it calls for one.
	-- (At the draft's end, read there: a long draft isn't copied for it.)
	local function search_key(): (string?, any, any)
		local t = Draft.end_token(b.text)
		if not t or t.trigger ~= "@" then
			return nil, nil, nil
		end
		local target: any = b.files()
		if type(target) ~= "table" then
			return nil, nil, nil
		end
		return `{target.device or ""}:{target.chat or target.space or ""}:{t.query}`, target, t
	end
	ui.effect(function()
		local key, target, t = search_key()
		if not key then
			search_gen += 1
			pending_key = nil
			return
		end
		if key == searched:peek() and key == answered:peek() then
			search_gen += 1
			pending_key = nil
			return
		end
		if key == pending_key then
			return
		end
		search_gen += 1
		local gen = search_gen
		pending_key = key
		ui.after(120, function()
			if gen ~= search_gen then
				return
			end
			local req = files.search(target, t.query)
			if not req then
				-- (Nothing to ask: answered, with nothing.)
				pending_key = nil
				answered:set(key)
				return
			end
			req:after(function(found: any)
				if gen ~= search_gen then
					return
				end
				pending_key = nil
				searched:set(key)
				answered:set(key)
				local items = {}
				for _, f in if type(found) == "table" then found else {} do
					if type(f) == "table" and type(f.path) == "string" and f.path ~= "" then
						local name = string.match(f.path, "([^/]+)/?$") or f.path
						local folder = string.match(f.path, "^(.*)/[^/]+/?$")
						table.insert(items, {
							value = f.path,
							label = name,
							detail = folder,
							file = not f.dir,
							dir = f.dir,
							link = require("@app/screens/chat/shared").file_link(f.path, f.dir),
						})
					end
				end
				search_failed:set(false)
				sources:set { ["@"] = items, ["/"] = {}, ["$"] = {} }
			end, function()
				if gen ~= search_gen then
					return
				end
				pending_key = nil
				searched:set(nil)
				answered:set(key)
				search_failed:set(true)
				sources:set { ["@"] = {}, ["/"] = {}, ["$"] = {} }
			end)
		end)
	end)
	local sections = {}
	for _, s in SECTIONS do
		table.insert(sections, { id = s.id, label = ui.t(s.key) })
	end
	return {
		lists = lists,
		sections = { ["@"] = sections },
		on_mention = function(item: any, trigger: string, token: string)
			if item.zeron then
				b.run(item.zeron)
			elseif trigger == "@" then
				Invocations.remember(item, trigger, token)
			else
				Invocations.remember(item, trigger)
			end
		end,
		enabled = function(trigger: string): boolean
			if trigger == "$" then
				return prefs.completion(b.agent()).dollar
			end
			return true
		end,
		empty = setmetatable({}, {
			__index = function(_, trigger: string): string?
				if trigger == "/" and not prefs.completion(b.agent()).separate then
					return ui.t("chat.composer.commands_or_skills"):get()
				end
				return nil
			end,
		}) :: any,
		-- Whether `@`'s search has yet to answer: what it counts isn't known.
		searching = function(trigger: string): boolean
			if trigger ~= "@" then
				return false
			end
			local key = search_key()
			return key ~= nil and answered:get() ~= key
		end,
		-- A search or a list that couldn't be had, said as Zeron's says it:
		-- `/` its commands (and its skills, not separate), `$` its skills.
		failed = function(trigger: string): string?
			if trigger == "@" then
				return if search_failed:get() then ui.t("chat.composer.couldnt_search_files"):get() else nil
			end
			local catalog = Invocations.catalog(invocation_key())
			if trigger == "$" then
				return Invocations.failed(catalog, "skill")
			end
			return Invocations.failed(catalog, "command")
				or (if prefs.completion(b.agent()).separate then nil else Invocations.failed(catalog, "skill"))
		end,
		-- A draft that is only one of Zeron's own commands (its token goes;
		-- anything carried stays).
		command_of = function(draft: string): string?
			return ZeronCommands.of_text(draft, (lists:peek() or {})["/"] or {})
		end,
	}
end

return M
