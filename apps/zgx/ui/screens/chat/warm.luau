-- A new chat's agent started while its first message is still being written (the engine's warm start, src/chat.rs `warm`), so Enter has it answering at once inste

local store = require("@app/screens/chat/store")

local M = {}

local RENEW_MS = 10000

export type Bind = {
	session: () -> string?,
	text: any,
	owner: () -> string,
	request: () -> any?,
}

export type Warm = {
	take: () -> string?,
	stop: () -> (),
}

local function length(s: any): number
	if (s :: any).len ~= nil then
		return s:len()
	end
	return #s:get()
end

function M.bind(b: Bind): Warm
	local id: string? = nil
	local typed = false
	local sent = ""
	local sent_at = 0
	local cleared = false
	local seen_on: string? = nil
	local seen_len = 0

	local function stop()
		if id then
			store.unwarm(id)
		end
		id, typed, sent, cleared = nil, false, "", false
	end

	local function ask(req: any, force: boolean)
		if req == nil then
			stop()
			return
		end
		local key = `{req.model or ""}|{req.effort or ""}|{tostring(req.fast)}|{req.access or ""}|{tostring(req.plan)}|{req.cwd or ""}|{req.device or ""}`
		local keys = {}
		for k, v in (req.options or {}) :: { [string]: any } do
			table.insert(keys, `{k}={tostring(v)}`)
		end
		table.sort(keys)
		key ..= "|" .. table.concat(keys, ",")
		if id ~= nil and key == sent and not force then
			return
		end
		if id == nil then
			id = store.new_id()
		end
		sent, sent_at = key, ui.now()
		store.warm(id :: string, req, typed)
	end

	ui.effect(function()
		local on = b.owner()
		local n = length(b.text)
		if on ~= seen_on then
			if id ~= nil and seen_on == "" and seen_len == 0 then
				stop()
			end
			seen_on, seen_len = on, n
			return
		end
		if n == seen_len then
			return
		end
		seen_len = n
		if on ~= "" then
			if id ~= nil then
				stop()
			end
			return
		end
		if n > 0 then
			local was_cleared = cleared
			cleared = false
			if id == nil or not typed or was_cleared or ui.now() - sent_at >= RENEW_MS then
				local first = not typed or was_cleared
				typed = true
				ask(b.request(), first or id ~= nil)
			end
		elseif id ~= nil and not cleared then
			cleared = true
			store.warm_cleared(id :: string)
		end
	end)

	ui.effect(function()
		local req = b.request()
		if id ~= nil and b.session() == nil then
			ask(req, false)
		end
	end)

	ui.on_cleanup(stop)

	return {
		take = function(): string?
			local taken = id
			if taken ~= nil then
				store.warm_taken(taken)
			end
			id, typed, sent, cleared = nil, false, "", false
			return taken
		end,
		stop = stop,
	}
end

return M
