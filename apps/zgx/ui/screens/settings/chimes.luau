-- The sessions' chimes, as the shipping app plays them (crates/ui shell.rs, its one session detector; crates/engine desktop_notify's `ping_since`): a chat waiting

local host = require("@app/screens/settings/host")
local sessions = require("@account/sessions")
local prefs = require("@app/screens/settings/prefs")

local M = {}

type Seen = { status: string, turn: string? }

local seen = ui.state("settings_chimes_seen_turns", {} :: { [string]: Seen })

local settling = ui.state("settings_chimes_settling", {} :: { [string]: { turn: string, at: number } })

local SETTLE = 2000

local SOUND: { [string]: string } = {
	input = "request",
	failed = "attention",
}

local function busy(status: string): boolean
	return status == "working" or status == "waiting" or status == "input" or status == "failed"
end

local function louder(ring: string?, sound: string): string?
	if not prefs.chimes(sound) then
		return ring
	end
	if ring == nil or sound == "attention" or (sound == "request" and ring == "done") then
		return sound
	end
	return ring
end

local connection = ui.shared("engine.connection", 0)
local playing_connection = ui.state("settings_chimes_engine", nil :: number?)

local function play(ring: string?)
	if ring and playing_connection:peek() ~= connection:peek() then
		host.invoke("sound.play", ring)
	end
end

ui.effect(function()
	local now = sessions.now:get()
	if now.state ~= "ready" then
		return
	end
	local before = seen:peek()
	local after: { [string]: Seen } = {}
	local waits = table.clone(settling:peek())
	local moved = false
	local ring: string? = nil
	for _, c in now.chats do
		local status = c.status or ""
		local was = before[c.id]
		after[c.id] = { status = status, turn = c.turn or (was and was.turn) }
		if busy(status) and waits[c.id] then
			waits[c.id] = nil
			moved = true
		end
		if was ~= nil then
			if was.status ~= status and SOUND[status] then
				ring = louder(ring, SOUND[status])
			end
			if c.turn ~= nil and c.turn ~= was.turn and c.turn_fresh ~= false and not busy(status) then
				waits[c.id] = { turn = c.turn, at = ui.now() + SETTLE }
				moved = true
			end
		end
	end
	for id in waits do
		if after[id] == nil then
			waits[id] = nil
			moved = true
		end
	end
	seen:set(after)
	if moved then
		settling:set(waits)
	end
	play(ring)
end)

local function stand(upto: number)
	local waits = settling:peek()
	local left = {}
	local ring: string? = nil
	for id, w in waits do
		if w.at <= upto then
			local now = seen:peek()[id]
			if now and now.turn == w.turn and not busy(now.status) then
				ring = louder(ring, "done")
			end
		else
			left[id] = w
		end
	end
	settling:set(left)
	play(ring)
end
ui.effect(function()
	local soonest: number? = nil
	for _, w in settling:get() do
		soonest = if soonest then math.min(soonest, w.at) else w.at
	end
	if soonest then
		local upto: number = soonest
		ui.after(math.max(0, upto - ui.now()), function()
			stand(upto)
		end)
	end
end)

local VIEWPORT = "zgx-main"
local told = ui.state("settings_focus_told", "")
ui.effect(function()
	local generation = connection:get()
	if generation == 0 then
		return
	end
	local active = ui.window.active:get()
	local on = prefs.sounds:get()
	local params = {
		viewportId = VIEWPORT,
		focused = active,
		sessionSounds = {
			done = on and prefs.sound("done"):get(),
			request = on and prefs.sound("request"):get(),
			attention = on and prefs.sound("attention"):get(),
		},
	}
	local function tell()
		host.call("settings.engine", { method = "SetViewportFocus", params = params }):after(function(reply: any)
			if connection:peek() == generation then
				playing_connection:set(if reply and reply.playsSessionSounds then generation else nil)
			end
		end, function() end)
	end
	local key = ui.json.encode({ generation, params })
	if told:peek() ~= key then
		told:set(key)
		tell()
	end
	if active then
		ui.every(20000, tell)
	end
end)

return M
