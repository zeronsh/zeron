-- Dictation: hold the microphone or its shortcut, speak, let go, and the words land in the draft you can still edit (src/dictation.rs records and transcribes; Set

local Button = require("@ds/button")
local Icon = require("@ds/icon")
local toast = require("@ds/toast")
local keys = require("@app/screens/shell/keys")
local prefs = require("@app/screens/settings/prefs")
local route = require("@app/screens/shell/route")

local M = {}
M.state = ui.shared("dictation", { phase = "idle" } :: any)
M.active = ui.computed(function(): boolean
	local p = M.state:get().phase
	return p == "starting" or p == "listening" or p == "finalizing" or p == "late"
end)
M.levels = ui.shared("dictation_levels", {} :: { number })
M.phase = ui.computed(function(): string
	local p = M.state:get().phase
	return if p == "late" then "finalizing" else p
end)
local function active_for(id: string): any
	return ui.computed(function(): boolean
		return M.active:get() and (M.state:get().target or "main") == id
	end)
end

local function say(body: string?)
	toast.show { title = ui.t("chat.dictation.failed"):get(), body = body, tone = "warning" }
end
local function op(name: string)
	ui.call("dictation.call", { op = name }):after(function() end, function() end)
end

local binding: any = nil
local bindings: { any } = {}
local pending: any = nil
local send_pressed = false
-- The microphone pressed this tick: the focus it takes from the draft is no
-- reason to stop (hands free, the press that ends the recording).
local mic_pressed = false

local function valid(p: any): boolean
	if binding == nil or p.binding ~= binding or binding.key() ~= p.key or binding.blocked() then return false end
	if p.text ~= "" and binding.value:peek() == "" then return false end
	return binding.editor:peek() ~= nil
end
function M.cancel()
	local capturing = pending ~= nil or M.active:peek()
	pending = nil
	if capturing then op("cancel") end
end
function M.begin(serial: number, target: string?)
	if target then
		binding = nil
		for _, own in bindings do
			if own.id == target then binding = own; break end
		end
	end
	pending = nil
	if binding == nil or binding.blocked() then op("cancel") return end
	local el = binding.editor:peek()
	if el == nil then op("cancel") return end
	local a, b = el:selection_bytes()
	if a == nil or b == nil then op("cancel") return end
	el:focus()
	pending = { serial = serial, since = ui.now(), binding = binding, key = binding.key(), text = binding.value:peek(), a = a, b = b, send = false }
	ui.invoke("dictation.guard", { target = binding.id })
end
function M.before_send(target: string?): boolean
	if pending and target and pending.binding.id ~= target then
		M.cancel()
		return false
	end
	if pending and M.active:peek() then
		if not valid(pending) then M.cancel() return true end
		pending.send = true
		op("stop")
		return true
	end
	return M.active:peek()
end

ui.effect(function()
	local seconds = prefs.dictation_keep:get()
	pcall(function()
		ui.call("dictation.call", { op = "keep", seconds = seconds }):after(function() end, function() end)
	end)
end)

ui.effect(function()
	local model = prefs.dictation_model:get()
	pcall(function()
		ui.call("dictation.call", { op = "use", model = model }):after(function() end, function() end)
	end)
end)

local TAP = 300
local starting, held, since = false, false, 0
local from_shortcut = ui.state("dictation_shortcut_held", false)
local chord_key: string? = nil
local function chord_part(e: any): boolean
	return chord_key ~= nil and type(e.key) == "string" and string.lower(e.key) == chord_key
end
-- Hands free (Settings → Voice): a press starts, the next one stops; letting
-- go does nothing.
local function toggling(): boolean
	return prefs.dictation_mode:peek() == "toggle"
end
local function finish()
	held = false
	from_shortcut:set(false)
	if toggling() then return end
	if starting or M.active:peek() then
		local tap = ui.now() - since < TAP
		op(if tap then "cancel" else "stop")
		if tap and not M.state:peek().asking then toast.show { title = ui.t("chat.dictation.hold_hint"):get() } end
	end
end
local function start(combo: string?, target: string?)
	if not prefs.dictation:peek() then route.settings("voice") return end
	-- Hands free, pressed again while recording: the words come.
	if toggling() and M.active:peek() then
		if M.state:peek().phase == "starting" or M.state:peek().phase == "listening" then op("stop") end
		-- (Back to the draft, where the words land.)
		local p = pending
		ui.after(0, function()
			local el = p and p.binding.editor:peek()
			if el and pending == p then el:focus() end
		end)
		return
	end
	if starting or M.active:peek() then return end
	starting, held, since = true, true, ui.now()
	local chord = combo ~= nil and string.find(combo, "+", 1, true) ~= nil
	from_shortcut:set(chord)
	chord_key = if chord then string.lower(string.match(combo :: string, "([^+]+)$") or "") else nil
	local device = prefs.dictation_input:peek()
	ui.call("dictation.call", { op = "start", device = if device == "system" then nil else device, model = prefs.dictation_model:peek(), hold = combo, target = target }):after(function(r: any)
		starting = false
		M.begin(r.serial, target)
		-- (Let go already: held, it ends now; hands free, it records on.)
		if not held and not toggling() then op(if ui.now() - since < TAP then "cancel" else "stop") end
	end, function(err: any)
		starting, held = false, false
		from_shortcut:set(false)
		local why = if type(err) == "table" then tostring(err.message) else tostring(err)
		if why == "no_model" then
			route.settings("voice")
		else
			say(why)
		end
	end)
end
local held_keys = ui.modifiers
ui.effect(function()
	if not from_shortcut:get() then return end
	local m = held_keys
	local cmd = if string.find(ui.shortcut_text("cmd"), "⌘", 1, true) then m.meta:get() else m.control:get()
	local ctrl, alt, shift = m.control:get(), m.alt:get(), m.shift:get()
	local combo = keys.combo("shell.dictate")
	if (string.find(combo, "cmd+", 1, true) and not cmd)
		or (string.find(combo, "ctrl+", 1, true) and not ctrl)
		or (string.find(combo, "alt+", 1, true) and not alt)
		or (string.find(combo, "shift+", 1, true) and not shift) then finish() end
end)
local command = keys.get("shell.dictate") :: any
ui.command {
	id = command.id, title = keys.title(command), menu = command.menu, key = keys.key(command.id),
	run = function() start(keys.combo(command.id)) end,
}
local function Mic(target: string): Node
	local released = -1000
	return Button {
		id = "dictation-microphone", tone = "ghost", shape = "pill", size = "sm", icon = true,
		label = function(): string
			if prefs.dictation_mode:get() ~= "toggle" then return ui.t("chat.dictation.hold"):get() end
			return ui.t(if M.active:get() then "chat.dictation.toggle_stop" else "chat.dictation.toggle"):get()
		end,
		on_press = function()
			mic_pressed = true
			ui.after(0, function() mic_pressed = false end)
			start(nil, target)
		end,
		on_release = function() released = ui.now(); finish() end,
		on_key = function(e)
			if e.key == "Escape" then M.cancel(); return true end
			if e.key == "Enter" or e.key == "Space" then if not e["repeat"] then start(e.key, target) end; return true end
			return false
		end,
		on_key_up = function(e)
			if e.key == "Enter" or e.key == "Space" then finish(); return true end
			return false
		end,
		on_click = function()
			if ui.now() - released < 100 then return end
			if toggling() or not M.active:peek() then start(nil, target) else op("stop") end
		end,
		Icon { name = "microphone", size = 18 },
	}
end

function M.bind(value: any, key: () -> string, blocked: () -> boolean, id: string): any
	local own: any = {
		editor = ui.ref(), value = value, key = key, blocked = blocked, id = id,
		dictating = active_for(id),
		mic = function(): Node return Mic(id) end,
		levels = M.levels, phase = M.phase,
		unlimited = function(): boolean
			return prefs.dictation_model:get() == "elevenlabs-scribe"
		end,
		status = function(): string
			local p = M.state:get().phase
			return ui.t(if p == "finalizing" or p == "late" then "chat.dictation.transcribing" elseif p == "starting" then "chat.dictation.starting" else "ds.composer.listening"):get()
		end,
		cancel = M.cancel,
		on_change = function() if pending and not valid(pending) then M.cancel() end end,
		on_caret = function() if pending and not valid(pending) then M.cancel() end end,
		on_blur = function() if not toggling() and not send_pressed and not mic_pressed and pending then M.cancel() end end,
		on_send_press = function()
			send_pressed = true
			ui.after(0, function() send_pressed = false end)
		end,
		on_key = function(e: any): boolean
			if not chord_part(e) then return false end
			if e["repeat"] then return true end
			chord_key = nil
			return false
		end,
		on_key_up = function(e: any): boolean
			if chord_part(e) then chord_key = nil end
			local hold = M.state:peek().hold
			if not (pending and hold) or type(e.key) ~= "string" then return false end
			if string.lower(e.key) ~= string.lower(string.match(hold, "([^+]+)$") or hold) then return false end
			finish()
			return true
		end,
		before_send = function(): boolean return M.before_send(id) end,
	}
	own.on_focus = function()
		if binding ~= own then
			if pending then M.cancel() end
			binding = own
		end
	end
	table.insert(bindings, own)
	if binding == nil then binding = own end
	ui.effect(function()
		value:len()
		key()
		local no = blocked()
		if pending and pending.binding == own and (no or not valid(pending)) then M.cancel() end
	end)
	ui.effect(function()
		if not toggling() and ui.window.active:get() == false and pending then M.cancel() end
	end)
	ui.on_cleanup(function()
		local at = table.find(bindings, own)
		if at then table.remove(bindings, at) end
		if binding == own then
			binding = nil
			M.cancel()
		end
	end)
	return own
end

local function composing(): boolean
	local ok, yes = pcall(ui.call_sync, "dictation.composing")
	return ok and yes == true
end
local function land(p: any, text: string)
	if pending ~= p then return end
	if composing() then
		if not p.waiting then
			p.waiting = true
			ui.after(100, function()
				p.waiting = false
				land(p, text)
			end)
		end
		return
	end
	local ok = valid(p)
	pending = nil
	if not ok then op("cancel") return end
	if not string.find(text, "%S") then
		toast.show { title = ui.t("chat.dictation.no_speech"):get(), tone = "warning" }
		op("cancel")
		return
	end
	local el = p.binding.editor:peek()
	local now = p.binding.value:peek()
	local a, b = el:selection_bytes()
	a, b = math.min(a or #now, b or #now), math.max(a or #now, b or #now)
	local applied = el:replace_selection(text)
	if applied and p.send then
		local expected = string.sub(now, 1, a) .. text .. string.sub(now, b + 1)
		ui.after(0, function()
			if binding == p.binding and binding.key() == p.key and not binding.blocked() and binding.value:peek() == expected then
				binding.send()
			end
			op("cancel")
		end)
		return
	end
	op("cancel")
end

ui.effect(function()
	local s = M.state:get()
	local p = pending
	if p == nil then return end
	if s.serial ~= p.serial then M.cancel() return end
	if s.phase == "final" then
		land(p, s.text or "")
	elseif s.phase == "late" then
		if not p.told then
			p.told = true
			toast.show { title = ui.t("chat.dictation.late"):get(), body = ui.t("chat.dictation.late_body"):get() }
		end
	elseif s.phase == "failed" or s.phase == "cancelled" then
		pending = nil
		if s.phase == "failed" then say(s.error) end
	end
end)
return M
