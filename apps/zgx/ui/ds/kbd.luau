-- Keys: the one way the design system shows them, wherever it does (a
-- palette row's shortcut, a footer's legend, a menu item's keys, a
-- tooltip's): each key in a cap of its own (⌘ then N), a quiet wash of the
-- text's ink. Three tones: `quiet` beside a label of its own, `normal` in a
-- legend, `disabled` on what can't be done now.
--
-- `Kbd { keys = "cmd+shift+n" }` (as `ui.command`'s keys: on macOS the
-- modifiers as symbols in its order, ⌃⌥⇧⌘, then the key; elsewhere
-- Ctrl+Shift+N) or `Kbd { text = "esc" }` (shown as written, one cap).
-- `keys` may be a function (a row's number, as the list moves), `tone` too
-- (a menu item's, following whether it is enabled).

local locale = require("@self/locale")

-- The look of a cap.
local recipe = ui.variants {
	base = {
		items = "center",
		justify = "center",
		shrink = 0,
		weight = "$font.weight.medium",
		h = 18,
		min_w = 18,
		px = "$space.1",
		rounded = "$radius.sm",
		bg = "$zeron.secondary.bg",
		text_size = "$font.size.xs",
	},
	variants = {
		tone = {
			quiet = { color = "$text.tertiary" },
			normal = { color = "$text.secondary" },
			disabled = { color = "$text.disabled" },
		},
	},
	defaults = { tone = "normal" },
}

export type Tone = "quiet" | "normal" | "disabled"
export type Props = {
	keys: (string | () -> string)?,
	text: string?,
	tone: (Tone | () -> Tone)?,
}

local MODS: { { string } } = { { "ctrl", "⌃" }, { "alt", "⌥" }, { "shift", "⇧" }, { "cmd", "⌘" } }
local NAMED: { [string]: string } = {
	enter = "↵",
	["return"] = "↵",
	backspace = "⌫",
	delete = "⌦",
	escape = "⎋",
	tab = "⇥",
	space = "Space",
	up = "↑",
	arrowup = "↑",
	down = "↓",
	arrowdown = "↓",
	left = "←",
	arrowleft = "←",
	right = "→",
	arrowright = "→",
}
local mac = string.find(ui.shortcut_text("cmd+a"), "⌘", 1, true) ~= nil

local function split(spec: string): { string }
	if not mac then
		local out: { string } = {}
		for part in string.gmatch(ui.shortcut_text(spec), "[^+]+") do
			table.insert(out, part)
		end
		return out
	end
	local held: { [string]: boolean } = {}
	local key: string? = nil
	for part in string.gmatch(string.lower(spec), "[^+]+") do
		if part == "option" then
			part = "alt"
		elseif part == "control" then
			part = "ctrl"
		end
		if part == "cmd" or part == "shift" or part == "alt" or part == "ctrl" then
			held[part] = true
		else
			key = NAMED[part] or string.upper(part)
		end
	end
	local out: { string } = {}
	for _, m in MODS do
		if held[m[1]] then
			table.insert(out, m[2])
		end
	end
	if key then
		table.insert(out, key)
	end
	return out
end

local SPOKEN: { [string]: string } = {
	["⌘"] = "ds.kbd.spoken.command",
	["⇧"] = "ds.kbd.spoken.shift",
	["⌥"] = "ds.kbd.spoken.option",
	["⌃"] = "ds.kbd.spoken.control",
	["↩"] = "ds.kbd.spoken.return",
	["⌫"] = "ds.kbd.spoken.delete",
	["⌦"] = "ds.kbd.spoken.forward_delete",
	["⎋"] = "ds.kbd.spoken.escape",
	["⇥"] = "ds.kbd.spoken.tab",
	["↑"] = "ds.kbd.spoken.up",
	["↓"] = "ds.kbd.spoken.down",
	["←"] = "ds.kbd.spoken.left",
	["→"] = "ds.kbd.spoken.right",
	Space = "ds.kbd.space",
}
local function spoken(parts: { string }): string
	local words: { string } = {}
	for _, p in parts do
		local key = SPOKEN[p]
		table.insert(words, if key then locale.s(key) else p)
	end
	return table.concat(words, " ")
end

local function Kbd(props: Props): Node
	local keys = props.keys
	if type(keys) == "function" then
		return ui.presence(keys, function(now: string): Node
			return Kbd { keys = now, tone = props.tone }
		end)
	end
	local parts = if props.text then { props.text } else split((keys :: string?) or "")
	local style = { tone = props.tone or "normal" } :: any
	-- (One label for assistive technology; the caps themselves hidden.)
	local function said(): string
		return spoken(parts)
	end
	local row: { [any]: any } = { gap = "$zeron.space.hair", items = "center", shrink = 0, role = "img", label = said }
	for _, key in parts do
		-- ("Space" in the locale's words, the rest as written.)
		local text: any = if key == "Space" then locale.t("ds.kbd.space") else key
		table.insert(row, ui.row { variants = recipe(style), aria_hidden = true, ui.text { text, literal = true } })
	end
	return ui.row(row)
end

return Kbd
