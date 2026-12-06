--!strict

local Button = require("@self/button")
local control = require("@self/control")
local locale = require("@self/locale")
local Kbd = require("@self/kbd")

export type Props = {
	value: () -> string,
	on_change: (combo: string) -> (),
	label: (string | Message)?,
	clearable: boolean?,
	on_listening: ((listening: boolean) -> ())?,
}

local NAMED: { [string]: string } = {
	[" "] = "space",
	Tab = "tab",
	Enter = "enter",
	ArrowUp = "up",
	ArrowDown = "down",
	ArrowLeft = "left",
	ArrowRight = "right",
	Home = "home",
	End = "end",
	PageUp = "pageup",
	PageDown = "pagedown",
}

local M = {}

function M.combo_of(e: KeyEvent): string?
	if not (e.ctrl or e.alt or e.meta) then
		return nil
	end
	local key = NAMED[e.key]
	if not key and string.match(e.key, "^F%d+$") then
		local n = tonumber(string.sub(e.key, 2)) or 0
		key = if n >= 1 and n <= 20 then string.lower(e.key) else nil
	end
	if not key and e.code then
		local letter = string.match(e.code, "^Key(%a)$") or string.match(e.code, "^Digit(%d)$")
		key = if letter then string.lower(letter) else nil
	end
	if not key and string.match(e.key, "^%w$") then
		key = string.lower(e.key)
	end
	if not key then
		return nil
	end
	local off_mac = e.cmd ~= e.meta
	local parts = {}
	if e.ctrl and not off_mac then
		table.insert(parts, "ctrl")
	end
	if e.meta and off_mac then
		table.insert(parts, "meta")
	end
	if e.alt then
		table.insert(parts, "alt")
	end
	if e.shift then
		table.insert(parts, "shift")
	end
	if (e.meta and not off_mac) or (e.ctrl and off_mac) then
		table.insert(parts, "cmd")
	end
	table.insert(parts, key)
	return table.concat(parts, "+")
end

function M.shown(combo: string): string
	return if combo == "" then locale.s("ds.shortcut_recorder.none") else ui.shortcut_text(combo)
end

M.Recorder = ui.component(function(props: Props): Node
	local listening = ui.use_state(false)
	local button = ui.ref()
	local function stop(refocus: boolean)
		listening:set(false)
		if props.on_listening then
			props.on_listening(false)
		end
		if refocus then
			local el = button:peek()
			if el then
				el:focus()
			end
		end
	end
	local function heard(e: KeyEvent): boolean
		if e.key == "Escape" then
			stop(true)
			return true
		end
		if props.clearable and (e.key == "Backspace" or e.key == "Delete") and not (e.ctrl or e.alt or e.meta) then
			props.on_change("")
			stop(true)
			return true
		end
		local combo = M.combo_of(e)
		if combo then
			props.on_change(combo)
			stop(true)
		end
		return true
	end
	return ui.row {
		relative = true,
		Button {
			ref = button,
			-- (Ghost: its caps are the control's face.)
			tone = "ghost",
			size = "sm",
			label = function(): string
				if listening:get() then
					return locale.s("ds.shortcut_recorder.press")
				end
				local name = control.text(props.label) or locale.s("ds.shortcut_recorder.name")
				return locale.s("ds.shortcut_recorder.change", { name = name, keys = M.shown(props.value()) })
			end,
			on_click = function()
				listening:set(true)
				if props.on_listening then
					props.on_listening(true)
				end
			end,
			ui.show(listening, ui.text {
				function(): string
					return locale.s("ds.shortcut_recorder.press_waiting")
				end,
			}, ui.presence(props.value, function(combo: string): Node
				if combo == "" then
					return ui.text { function(): string
						return M.shown("")
					end }
				end
				return Kbd { keys = combo }
			end)),
		},
		ui.show(listening, ui.div {
			capture_keys = true,
			focusable = true,
			focus = { outline = 0, border = 0 },
			label = function(): string
				return locale.s("ds.shortcut_recorder.press")
			end,
			absolute = true,
			left = 0,
			top = 0,
			right = 0,
			bottom = 0,
			pointer_events = "none",
			on_mount = function(el)
				el:focus()
			end,
			on_key = heard,
			on_blur = function()
				if listening:peek() then
					stop(false)
				end
			end,
		}),
	} :: any
end)

return M
