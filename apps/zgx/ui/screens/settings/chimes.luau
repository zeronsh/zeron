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

local function louder(ring: string?, sound: string): string
	if ring == nil or sound == "attention" or (sound == "request" and ring == "done") then
		return sound
	end
	return ring
end

local function play(ring: string?)
	if ring and prefs.chimes(ring) then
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
	-- (Written only when something in it moved: rewritten every push, its
	-- hundreds of chats were converted again each time for nothing.)
	local changed = false
	for id, a in after do
		local b = before[id]
		if not b or b.status ~= a.status or b.turn ~= a.turn then
			changed = true
			break
		end
	end
	if not changed then
		for id in before do
			if after[id] == nil then
				changed = true
				break
			end
		end
	end
	if changed then
		seen:set(after)
	end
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
local told = ui.state("settings_focus_told", nil :: boolean?)
local function tell(focused: boolean)
	told:set(focused)
	host.call("settings.engine", { method = "SetViewportFocus", params = { viewportId = VIEWPORT, focused = focused } })
		:after(function() end, function() end)
end
ui.effect(function()
	local active = ui.window.active:get()
	if active ~= told:peek() then
		tell(active)
	end
	if active then
		ui.every(20000, function()
			tell(true)
			return true
		end)
	end
end)

return M
