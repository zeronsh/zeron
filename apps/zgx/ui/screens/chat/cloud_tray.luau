-- A chat's Cloud machine, on its composer's deck: tracked reads and the actions, nothing drawn.

local cloud = require("@account/cloud")
local logic = require("@app/screens/chat/cloud_machine")
local route = require("@app/screens/shell/route")
local Held = require("@app/screens/chat/held")

local M = {}

local PUT_AWAY = ui.persist("cloud_alerts_put_away", {} :: { [string]: { [string]: string } })
local HOUR = ui.state("cloud_alerts_hour", 0)

export type Bind = {
	chat: () -> string?,
	device: () -> string?,
	running: (() -> boolean)?,
	queue: (() -> { any })?,
	waiting: (() -> { any }?)?,
	retry: ((message: string?) -> ())?,
	sending: (() -> boolean)?,
}

function M.bind(c: Bind): any
	local b: any = {}
	cloud.follow(function(): boolean
		return c.chat() ~= nil and cloud.on_device(c.device())
	end)
	ui.effect(function()
		if not cloud.on_device(c.device()) then
			return
		end
		HOUR:set(os.time() // 3600)
		ui.every(60000, function()
			local h = os.time() // 3600
			if HOUR:peek() ~= h then
				HOUR:set(h)
			end
		end)
	end)
	function b.session(): any
		return cloud.session_for(c.chat(), c.device())
	end
	ui.effect(function()
		local s = b.session()
		if s and HOUR:get() > 0 then
			local settled = logic.settle(PUT_AWAY:peek(), s, HOUR:get() * 3600)
			if settled ~= PUT_AWAY:peek() then
				PUT_AWAY:set(settled)
			end
		end
	end)
	local function owner(): string?
		local s = b.session()
		return s and s.chat
	end
	function b.wake_state(): any
		return cloud.wake_state(owner())
	end
	function b.hold_reason(): string?
		return logic.hold_reason(b.session())
	end
	function b.now(): number
		HOUR:get()
		return os.time()
	end
	local function waited(list: { any }, at: (any) -> number?): logic.Waiting?
		local now, count, oldest = b.now(), 0, 0
		for _, x in list do
			local t = at(x)
			if t and now - t > logic.LONG_WAIT then
				count += 1
				oldest = math.max(oldest, now - t)
			end
		end
		return if count > 0 then { count = count, age = oldest } else nil
	end
	local sent_failed: () -> { failure: string, message: string? }?
	local function about_to_go(): { any }
		local out = {}
		for _, q in (if c.queue then c.queue() else {}) do
			table.insert(out, q)
		end
		local waiting = logic.waiting_of(if c.waiting then c.waiting() else nil, b.now())
		for _, w in waiting do
			table.insert(out, w)
		end
		return out
	end
	sent_failed = function(): { failure: string, message: string? }?
		local _, failed = logic.waiting_of(if c.waiting then c.waiting() else nil, b.now())
		return failed
	end
	b.alert = ui.computed(function(): logic.Alert?
		local s = b.session()
		if not s then
			return nil
		end
		local put_away = PUT_AWAY:get()
		return logic.alert(s, {
			now = HOUR:get() * 3600,
			failure = b.wake_state().failure,
			send_failed = sent_failed(),
			queued_old = waited(about_to_go(), function(q: any): number?
				return q.at
			end),
			dismissed = function(kind: string, level: string): boolean
				return logic.dismissed(put_away, s.chat, kind, level)
			end,
		})
	end)
	b.picker = ui.computed(function(): logic.Picker?
		local s, a = b.session(), b.alert:get()
		if not s or not a or not a.picks then
			return nil
		end
		return logic.picker(s, cloud.machines(), a, { running = c.running ~= nil and c.running() })
	end)
	b.alerts = ui.computed(function(): { any }
		local a = b.alert:get()
		if not a then
			return {}
		end
		local w = b.wake_state()
		local s = b.session()
		return {
			logic.deck_alert(a, b.picker:get(), {
				failure = w.failure,
				busy = w.busy,
				held = if s then #Held.of(s.chat) else 0,
				reason = logic.hold_reason(s),
			}),
		}
	end)
	function b.cloud_link(intent: boolean?): any
		local s = b.session()
		if not s then
			return nil
		end
		local a = b.alert:get()
		local line = if a and a.kind == "expiring" then nil else logic.line(s, { intent = intent, restarting = logic.size_name(cloud.machines(), cloud.resizing:get()[s.chat]) })
		if line and line.boot and c.sending and c.sending() then
			line = nil
		end
		return { line = line }
	end
	function b.dismiss()
		local s, a = b.session(), b.alert:peek()
		if not s or not a then
			return
		end
		if a.kind == "wake_failed" then
			cloud.clear_failure(s.chat)
		elseif a.level then
			PUT_AWAY:set(logic.dismiss(PUT_AWAY:peek(), s.chat, a.kind, a.level))
		end
	end
	function b.pick(machine: string)
		local s = b.session()
		if not s then
			return
		end
		if s.state == "ready" then
			cloud.resize(s.chat, machine)
		else
			cloud.wake(s.chat, machine)
		end
	end
	function b.wake()
		local chat = owner()
		if chat then
			cloud.wake(chat)
		end
	end
	function b.act(action: string?)
		local s = b.session()
		if not s then
			return
		end
		if action == "fresh" then
			cloud.fresh(s.chat, cloud.machine())
		elseif action == "retry" or action == "wake" then
			cloud.wake(s.chat)
		elseif action == "new_chat" then
			route.new_chat(s.space)
		elseif action == "retry_send" and c.retry then
			local failed = sent_failed()
			c.retry(if failed then failed.message else nil)
		end
	end
	function b.on_alert(id: string)
		local size = logic.size_of(id)
		if size then
			b.pick(size)
			return
		end
		local a = b.alert:peek()
		if a then
			local action = logic.way_on(a, b.picker:peek())
			b.act(action)
		end
	end
	return b
end

return M
