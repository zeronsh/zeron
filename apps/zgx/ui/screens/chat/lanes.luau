--!strict

local ds = require("@ds")
local locale = require("@ds/locale")
local SessionLanes = require("@ds/session_lanes")
local sessions = require("@account/sessions")
local route = require("@app/screens/shell/route")
local store = require("@app/screens/chat/store")

local M = {}

M.visible = ui.persist("chat_lanes_shown", false)

M.enabled = ui.state("chat_lanes_enabled", false)

function M.on(): boolean
	return M.enabled:get()
end

function M.shown(): boolean
	return M.enabled:get() and M.visible:get()
end

function M.toggle()
	M.visible:set(not M.visible:peek())
end

local function row(): sessions.Chat?
	local s = route.session:get()
	if not s then
		return nil
	end
	for _, c in sessions.now:get().chats do
		if c.id == s.id then
			return c
		end
	end
	return nil
end

function M.badge(): number
	local c = row()
	if not c then
		return 0
	end
	return (c.running_subagents or 0) + (c.working_side_chats or 0)
end

function M.side(id: string?): { sessions.Child }
	return sessions.children(id)
end

function M.subagents_of(messages: { any }): { any }
	local out, seen = {}, {}
	local function walk(tools: { any }?, at: number?)
		for _, t in tools or {} do
			local sub = t.subagent
			if sub and sub.ref and not seen[sub.ref] then
				seen[sub.ref] = true
				table.insert(out, { ref = sub.ref, title = sub.title or locale.s("chat.lanes.subagent"), status = sub.status, at = at })
			end
		end
	end
	local function blocks(list: { any }?, at: number?)
		for _, b in list or {} do
			walk(b.tools, at)
			blocks(b.blocks, at)
		end
	end
	for _, m in messages do
		walk(m.tools, m.started)
		blocks(m.blocks, m.started)
	end
	return out
end

local published = ui.shared("chat.subagents", {} :: { any })
local subagents = ui.computed(function(): { any }
	local out: { any } = {}
	for _, s in published:get() do
		table.insert(out, { ref = s.ref, title = s.title or locale.s("chat.lanes.subagent"), status = s.status, at = s.at })
	end
	return out
end)

function M.subagents(): { any }
	return subagents:get()
end

local CHILD = "chat:"

local asks = ui.shared("chat.asks", {} :: { [string]: string })
local ask_details = ui.shared("chat.ask_details", {} :: { [string]: any })
local OPTION = "option:"
local function ask_of(child: string): any
	local kind = asks:get()[child]
	local ask = ask_details:get()[child]
	if not kind or not ask then
		return nil
	end
	if ask.kind == "approval" then
		return {
			id = ask.request,
			code = ask.command,
			words = ask.detail,
			answers = {
				{ id = "deny", label = locale.s("chat.delegates.deny") },
				{ id = "once", label = locale.s("chat.delegates.allow"), primary = true },
			},
		}
	end
	local answers = {}
	for _, option in ask.options or {} do
		table.insert(answers, { id = OPTION .. option, label = option })
	end
	local picks = #answers > 0
	table.insert(answers, { id = "open", label = locale.s(if picks then "chat.delegates.other" else "chat.delegates.answer"), primary = not picks })
	return { id = ask.request, words = ask.detail, options = picks, answers = answers }
end
function M.tasks(session: string?): { any }
	local asking, active, finished = {}, {}, {}
	for _, s in subagents:get() do
		local task = { id = s.ref, kind = "agent", name = s.title }
		if s.status == "done" or s.status == "failed" then
			task.ended = s.status
			task.failed = s.status == "failed" or nil
			table.insert(finished, 1, task)
		else
			table.insert(active, task)
		end
	end
	local children = table.clone(sessions.children(session))
	table.sort(children, function(a: any, b: any): boolean
		return (a.created or 0) < (b.created or 0)
	end)
	for _, c in children do
		if c.child_kind ~= nil then
			local task: any = {
				id = CHILD .. c.id,
				kind = "agent",
				name = c.title,
				detail = sessions.ran_on(c),
			}
			local st = c.status
			if st == "working" or st == "waiting" or st == "input" then
				task.since = c.since
				task.stops = true
				if st == "input" then
					task.state = if asks:get()[c.id] == "approval" then "approval" else "input"
					task.ask = ask_of(c.id)
				elseif st == "waiting" then
					task.state = "waiting"
				end
				table.insert(if task.state == "approval" or task.state == "input" then asking else active, task)
			else
				task.ended = if st == "failed" then "failed" else "done"
				task.failed = st == "failed" or nil
				table.insert(finished, 1, task)
			end
		end
	end
	table.move(active, 1, #active, #asking + 1, asking)
	table.move(finished, 1, #finished, #asking + 1, asking)
	return asking
end

function M.open_task(session: string, ref: string)
	if string.sub(ref, 1, #CHILD) == CHILD then
		local id = string.sub(ref, #CHILD + 1)
		for _, c in sessions.children(session) do
			if c.id == id then
				M.open(session, { kind = "side_chat", id = c.id, title = c.title })
				return
			end
		end
		return
	end
	for _, s in subagents:peek() do
		if s.ref == ref then
			M.open_subagent(session, s)
			return
		end
	end
end

function M.child_of(ref: string): string?
	return if string.sub(ref, 1, #CHILD) == CHILD then string.sub(ref, #CHILD + 1) else nil
end

function M.answer_task(session: string, ref: string, answer: string, failed: () -> ())
	local child = M.child_of(ref)
	if answer == "open" then
		M.open_task(session, ref)
	elseif child then
		local ask = ask_details:peek()[child]
		local option = if string.sub(answer, 1, #OPTION) == OPTION then string.sub(answer, #OPTION + 1) else nil
		store.respond_child(child, if ask then ask.request else "", if option then "option" else answer, option):after(function() end, failed)
	end
end

local views: { [string]: any } = {}
function M.view(slot: string): any
	if not views[slot] then
		views[slot] = {
			session = ui.shared(`chat.lane.{slot}.session`, nil :: any),
			messages = ui.shared(`chat.lane.{slot}.messages`, {} :: { any }),
			draft = ui.shared(`chat.lane.{slot}.draft`, { id = "", text = "" } :: any),
		}
	end
	return views[slot]
end

function M.watch(slot: string, id: string?, frozen: boolean?, chat: string?)
	ui.invoke("chat.open_lane", {
		slot = slot,
		id = if id then id else ui.null,
		frozen = frozen == true,
		chat = if chat then chat else ui.null,
	})
end

function M.new_id(): string
	local function hex(n: number): string
		local out = {}
		for _ = 1, n do
			table.insert(out, string.format("%x", math.random(0, 15)))
		end
		return table.concat(out)
	end
	return `{hex(8)}-{hex(4)}-4{hex(3)}-{string.format("%x", math.random(8, 11))}{hex(3)}-{hex(12)}`
end

M.opener = nil :: ((session: string, lane: { kind: string, id: string, title: string, data: any? }) -> ())?

function M.open(session: string, lane: { kind: string, id: string, title: string, data: any? })
	local opener = M.opener
	if opener then
		opener(session, lane)
	end
end

-- upload first. `session` is the chat whose panel the tab opens in; `owner`
-- (`{ id, cwd?, device? }`) the chat the subagent belongs to when that is
-- another (a side chat's, whose tab it was spawned from): its links are
-- resolved against that chat's folder and device (screens/chat/links/lane),
-- so the tab keeps them as `data.parent_session`.
function M.open_subagent(session: string, sub: any, owner: { id: string, cwd: string?, device: string? }?)
	local frozen = sub.status == "done" or sub.status == "failed"
	local parent: { id: string, cwd: string?, device: string? }? = nil
	if owner and type(owner.id) == "string" and owner.id ~= "" and owner.id ~= session then
		parent = { id = owner.id, cwd = owner.cwd, device = owner.device }
	end
	M.open(session, {
		kind = "subagent",
		id = sub.ref,
		title = sub.title or locale.s("chat.lanes.subagent"),
		data = { frozen = frozen, parent = if parent then parent.id else session, parent_session = parent },
	})
end

M.unsent = ui.state("chat_lanes_unsent", {} :: { [string]: string })
M.take_keys = ui.state("chat_lanes_take_keys", {} :: { [string]: boolean })
M.starts = ui.state("chat_lanes_starts", {} :: { [string]: { project: string?, device: string? } })

local function set_in(s: State<any>, key: string, value: any)
	local now = table.clone(s:peek())
	now[key] = value
	s:set(now)
end

function M.new_side_chat(session: string?, at: { project: string?, device: string? }?)
	if not session then
		ds.toast.show { title = locale.s("chat.lanes.need_conversation"), tone = "warning" }
		return
	end
	local id = M.new_id()
	if at and (at.project or at.device) then
		set_in(M.starts, id, { project = at.project, device = at.device })
	end
	set_in(M.unsent, id, session)
	set_in(M.take_keys, id, true)
	M.open(session, { kind = "side_chat", id = id, title = locale.s("chat.lanes.new_side_chat") })
end

function M.send_first(id: string, text: string, picks: { [string]: any }?, place: { [string]: any }?): any
	local parent = M.unsent:peek()[id]
	local result = { ok = nil :: boolean?, err = nil :: any, waiting = {} :: { any } }
	local promise = {
		after = function(_self: any, done: (any) -> (), failed: ((any) -> ())?)
			if result.ok == true then
				done(nil)
			elseif result.ok == false then
				if failed then
					failed(result.err)
				end
			else
				table.insert(result.waiting, { done = done, failed = failed })
			end
		end,
	}
	local function settle(ok: boolean, err: any)
		result.ok, result.err = ok, err
		for _, w in result.waiting do
			if ok then
				w.done(nil)
			elseif w.failed then
				w.failed(err)
			end
		end
	end
	local made: { [string]: any } = { parent = parent, id = id }
	if place then
		made.project, made.device, made.branch, made.cwd = place.project, place.device, place.branch, place.cwd
		made.no_project = place.project == nil or nil
	end
	sessions.create(made):after(function()
		set_in(M.unsent, id, nil)
		local req: { [string]: any } = if picks then table.clone(picks) else {}
		req.session, req.text, req.fresh = id, text, true
		if place then
			req.project, req.branch, req.cwd = place.project, place.branch, place.cwd
			req.worktree = place.worktree or nil
		end
		store.send(req :: any):after(function()
			settle(true, nil)
		end, function(err: any)
			settle(false, err)
		end)
	end, function(err: any)
		settle(false, { message = locale.s("chat.lanes.couldnt_create") })
	end)
	return promise
end

M.forks = ui.state("chat_lanes_forks", {} :: { [string]: any })

local function start_fork(id: string, source: string)
	set_in(M.forks, id, { source = source, state = "forking" })
	sessions.fork(source, nil, id):after(function()
		set_in(M.forks, id, nil)
	end, function(err: any)
		local why = if type(err) == "table" and err.message then tostring(err.message) else tostring(err)
		set_in(M.forks, id, { source = source, state = "failed", error = why })
	end)
end

function M.fork(session: string?)
	if not session then
		ds.toast.show { title = locale.s("chat.lanes.need_conversation"), tone = "warning" }
		return
	end
	local id = M.new_id()
	M.open(session, { kind = "side_chat", id = id, title = locale.s("chat.lanes.side_chat") })
	start_fork(id, session)
end

function M.retry_fork(id: string)
	local f = M.forks:peek()[id]
	if f then
		start_fork(id, f.source)
	end
end

function M.Card(): Node
	local function session(): string?
		local s = route.session:get()
		return if s then s.id else nil
	end
	return SessionLanes {
		session = session,
		side = function(): { any }
			return M.side(session())
		end,
		subagents = function(): { any }
			local s = store.session:get()
			return if s and s.id == session() then M.subagents() else {}
		end,
		on_new = function()
			M.new_side_chat(session())
		end,
		on_fork = function()
			M.fork(session())
		end,
		on_open_side = function(child: any)
			local s = session()
			if s then
				M.open(s, { kind = "side_chat", id = child.id, title = child.title })
			end
		end,
		on_open_subagent = function(sub: any)
			local s = session()
			if s then
				M.open_subagent(s, sub)
			end
		end,
	}
end

function M.Overlay(): Node
	return ui.show(M.shown, ui.column {
		absolute = true,
		top = ui.raw(12, "the card's inset from the page's corner"),
		right = ui.raw(12, "the card's inset from the page's corner"),
		M.Card(),
	})
end

return M
