--!strict
--   previews.known(chat)     the host has answered for it: it is the chat
--                            watched and its first frame came (tracked)

local M = {}

local shared = ui.shared("previews", nil :: any)

local users: { { chat: string, n: number } } = {}
local watched: string? = nil

local function settle()
	local want = if #users > 0 then users[#users].chat else nil
	if want == watched then
		return
	end
	watched = want
	pcall(function()
		if want then
			ui.invoke("previews.watch", { chatId = want })
		else
			ui.invoke("previews.unwatch", nil)
		end
	end)
end

function M.use(chat: string): () -> ()
	local me = { chat = chat, n = 1 }
	table.insert(users, me)
	settle()
	local released = false
	return function()
		if released then
			return
		end
		released = true
		local at = table.find(users, me)
		if at then
			table.remove(users, at)
		end
		settle()
	end
end

local function of(chat: string?): any?
	local p = shared:get()
	if type(p) ~= "table" or chat == nil or p.chat ~= chat then
		return nil
	end
	return p
end

function M.services(chat: string?): { any }
	local p = of(chat)
	return if p and type(p.services) == "table" then p.services else {}
end

function M.known(chat: string?): boolean
	local p = of(chat)
	return p ~= nil and p.ready == true
end

function M.looking(chat: string?): boolean
	local p = of(chat)
	return p ~= nil and p.ready ~= true
end

function M.trouble(chat: string?): string?
	local p = of(chat)
	if p and type(p.error) == "string" and p.error ~= "" then
		return p.error
	end
	return nil
end

M.SETTLE_MS = 5000
M.GRACE_MS = 10000
local TICK_MS = 250

function M.hold(chat: () -> string?): () -> { any }
	local shown = ui.use_state({} :: { any })
	local busy = ui.use_state(false)
	local clock = 0
	local seq = 0
	local seeded = false
	local said = ""
	local held: { [string]: { sv: any, open: boolean, shown: boolean, due: number?, order: number } } = {}
	local function publish()
		local list = {}
		local pending = false
		for _, e in held do
			if e.shown then
				table.insert(list, e)
			end
			if e.due then
				pending = true
			end
		end
		table.sort(list, function(a, b)
			return a.order < b.order
		end)
		local out = {}
		local says = {}
		for _, e in list do
			local row = table.clone(e.sv)
			row.closed = if e.open then nil else true
			table.insert(out, row)
			local sv = e.sv
			table.insert(says, `{sv.id}:{sv.port}:{e.open}:{sv.name}:{sv.url}:{sv.device}:{sv.process}:{sv.command}`)
		end
		local sig = table.concat(says, "\n")
		if sig ~= said then
			said = sig
			shown:set(out)
		end
		busy:set(pending)
	end
	ui.effect(function()
		local p = of(chat())
		if p == nil or p.ready ~= true then
			table.clear(held)
			seeded = false
			publish()
			return
		end
		local first = not seeded
		seeded = true
		local now = ui.now()
		local here: { [string]: boolean } = {}
		for _, sv in (if type(p.services) == "table" then p.services else {}) :: { any } do
			local key = `{sv.id}:{sv.port}`
			here[key] = true
			local e = held[key]
			if e == nil then
				seq += 1
				local started = tonumber(sv.started) or 0
				local at_once = M.SETTLE_MS <= 0 or (first and started > 0 and now - started >= M.SETTLE_MS)
				held[key] = {
					sv = sv,
					open = true,
					shown = at_once,
					due = if at_once then nil else clock + M.SETTLE_MS,
					order = seq,
				}
			else
				e.sv = sv
				if not e.open then
					e.open = true
					e.due = nil
				end
			end
		end
		for key, e in held do
			if not here[key] and e.open then
				e.open = false
				if e.shown and M.GRACE_MS > 0 then
					e.due = clock + M.GRACE_MS
				else
					held[key] = nil
				end
			end
		end
		publish()
	end)
	ui.effect(function()
		if not busy:get() then
			return
		end
		ui.every(TICK_MS, function()
			clock += TICK_MS
			for key, e in held do
				if e.due and clock >= e.due then
					e.due = nil
					if e.open then
						e.shown = true
					else
						held[key] = nil
					end
				end
			end
			publish()
		end)
	end)
	return function(): { any }
		return shown:get()
	end
end

return M
