local CardSeed = require("@self/card_seed")
local FadeText = require("@self/fade_text")
local locale = require("@self/locale")

local M = {}

M.hidden = ui.persist("private_text_hidden", true)

local ALPHABET = "abcdefghjkmnpqrstuvwxyz23456789"
local KEEP = "[@%.%-_+]"
local STEP = 0x9e3779b9
local TWO_32 = 0x100000000

function M.stand_in(value: string): string
	local seed = CardSeed.hash(value)
	local out = table.create(#value)
	local n = #ALPHABET
	local place = 0
	for ch in string.gmatch(value, utf8.charpattern) do
		place += 1
		if string.find(ch, KEEP) then
			table.insert(out, ch)
		else
			local h = CardSeed.mix((seed + place * STEP) % TWO_32)
			local at = (h % n) + 1
			table.insert(out, string.sub(ALPHABET, at, at))
		end
	end
	return table.concat(out)
end

local BLUR = 3
-- How long the pointer rests on an address that has no reveal of its own
-- (in a row pressed as a whole) before it shows: longer than a pass.
local REST_MS = 800

local TEXT = { text_size = true, line_height = true, weight = true, color = true, font = true, align = true }

export type Props = {
	[number]: any,
	truncate: boolean?,
	reveal: boolean?,
	text_size: any?,
	line_height: any?,
	weight: any?,
	color: any?,
	name: (string | Message)?,
	grow: number?,
	shrink: number?,
	min_w: any?,
	max_w: any?,
}

local function text_of(props: Props, content: () -> string): Node
	local p: { [any]: any } = { content }
	for k, v in props :: any do
		if TEXT[k] then
			p[k] = v
		end
	end
	if props.truncate then
		p.grow = 1
		p.min_w = 0
		return FadeText(p)
	end
	return ui.text(p)
end

local function box_of(props: Props): { [any]: any }
	local p: { [any]: any } = {}
	for k, v in props :: any do
		if type(k) == "string" and not TEXT[k] and k ~= "truncate" and k ~= "name" and k ~= "reveal" then
			p[k] = v
		end
	end
	p.min_w = p.min_w or 0
	return p
end

local Hidden = ui.component(function(p: { props: Props, value: () -> string }): Node
	local props, value = p.props, p.value
	local shown = ui.use_state(false)
	local function toggle()
		shown:set(not shown:peek())
	end
	local box = box_of(props)
	box.items = "center"
	if props.reveal ~= false then
		box.role = "switch"
		box.label = props.name or locale.t("ds.private_text.show_email")
		box.checked = function(): boolean
			return shown:get()
		end
		box.focusable = true
		box.cursor = "pointer"
		box.on_click = toggle
		box.on_key = function(e: any): boolean
			if e.key == "Enter" or e.key == " " then
				toggle()
				return true
			end
			return false
		end
		box.focus = { outline = "$zeron.focus.width", outline_color = "$zeron.focus.ring", outline_offset = ui.raw(2, "the ring clear of the text's own ink") }
	else
		-- (The click is the row's, so the pointer resting on the address
		-- shows it instead, and leaving hides it again: in a menu's row,
		-- the model picker's account, still the owner's to read. Resting,
		-- not passing: a pointer crossing it on the way to a press, on a
		-- shared screen, shows nothing.)
		local inside_now = false
		box.on_hover = function(inside: boolean)
			inside_now = inside
			if not inside then
				shown:set(false)
				return
			end
			ui.after(REST_MS, function()
				if inside_now then
					shown:set(true)
				end
			end)
		end
	end
	table.insert(
		box,
		ui.presence(function(): boolean
			return shown:get()
		end, function(is_shown: boolean): Node
			if is_shown then
				return text_of(props, value)
			end
			return ui.div {
				blur = BLUR,
				selectable = false,
				aria_hidden = true,
				min_w = 0,
				text_of(props, function(): string
					return M.stand_in(value())
				end),
			}
		end, { min_w = 0, enter = { opacity = { 0, 1 }, duration = 120 } })
	)
	return ui.row(box)
end)

function M.Text(props: Props): Node
	local given: any = props[1]
	local function value(): string
		if type(given) == "function" then
			return (given :: () -> string?)() or ""
		end
		return (given :: string?) or ""
	end
	return ui.presence(function(): boolean
		return M.hidden:get()
	end, function(hidden: boolean): Node
		if hidden then
			return Hidden { props = props, value = value }
		end
		local box = box_of(props)
		table.insert(box, text_of(props, value))
		return ui.row(box)
	end, { min_w = 0 })
end

return setmetatable(M, {
	__call = function(_: any, props: Props): Node
		return M.Text(props)
	end,
})
