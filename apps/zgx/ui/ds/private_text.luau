-- Text kept private while the screen may be seen (shared, recorded): an
-- email address, drawn blurred while `PrivateText.hidden` is on.
--
--   PrivateText { "mara@halcyon.dev" }                    -- a string,
--   PrivateText { function() return me:get().email end } -- or a function
--
-- Hidden, the real text is never drawn, not even behind the blur: what's
-- drawn is a stand-in of the same length, the same for the same text every
-- time (its letters from a hash of it), with `@ . - _ +` kept where they
-- are so it still reads as an address. That stand-in is blurred, so even a
-- blur undone gives back only letters that were never the address, and it
-- can't be selected or copied. A click (or Enter) shows that one address
-- crisply; another hides it. The reveal is the
-- instance's own and isn't kept. Off, it's plain text.
--
-- `style` and `tone` set its type, as ds.Text's (or `color` its ink), and
-- `truncate` fades its end where it doesn't fit (FadeText). Its height and
-- baseline are the text's in every state, so nothing moves as it switches.

local CardSeed = require("@self/card_seed")
local FadeText = require("@self/fade_text")
local Text = require("@self/text")
local control = require("@self/control")
local locale = require("@self/locale")
local motion = require("@self/motion")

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

-- Props that style the text (the rest of a PrivateText's are its box's).
local TEXT = { style = true, tone = true, text_size = true, line_height = true, weight = true, color = true, font = true, align = true }

export type Props = {
	[number]: any,
	truncate: boolean?,
	reveal: boolean?,
	style: Text.Style?,
	tone: Text.Tone?,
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
	return if p.style or p.tone then Text(p :: any) else ui.text(p)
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
		box.focus = control.ring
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
		end, { min_w = 0, enter = motion.timed({ opacity = { 0, 1 } }, "fast") })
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
