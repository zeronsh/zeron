local material = require("@self/material")
local locale = require("@self/locale")

local M = {}

export type Accent = { value: string, label: string, preset: boolean? }

local function accent(value: string, preset: boolean?): Accent
	return setmetatable({ value = value, preset = preset }, {
		__index = function(_, field: string): string?
			if field == "label" then
				return if value == "zeron" then "Zeron" else locale.s(`ds.look.accent.{value}`)
			end
			return nil
		end,
	}) :: any
end

M.ACCENTS = {
	accent("default"),
	accent("zeron", true),
	accent("orange", true),
	accent("amber", true),
	accent("green", true),
	accent("cyan", true),
	accent("blue", true),
	accent("pink", true),
} :: { Accent }

M.accent = ui.persist("accent", "default")

function M.find(value: string): Accent
	for _, a in M.ACCENTS do
		if a.value == value then
			return a
		end
	end
	return M.ACCENTS[1]
end

function M.ink(a: Accent): string
	return `$zeron.accents.{a.value}`
end

function M.theme(value: string?): { [string]: any }?
	local a = M.find(value or M.accent:get())
	if not a.preset then
		return nil
	end
	local set = `$zeron.accent_set.{a.value}`
	return {
		accent = `$zeron.accents.{a.value}`,
		["accent.hover"] = `{set}.hover`,
		["zeron.accent.active"] = `{set}.active`,
		["zeron.tone.accent.ink"] = `{set}.ink`,
	}
end

M.TEXT_SIZES = { 12, 13, 14, 15, 16 }
M.text_size = ui.persist("text_size", 13)

local SIZED = {
	"font.size.xs", "font.size.sm", "font.size.md", "font.size.lg", "font.size.xl", "font.size.xxl",
	"font.line.xs", "font.line.sm", "font.line.md", "font.line.lg", "font.line.xl", "font.line.xxl",
	"zeron.prose.size", "zeron.prose.line",
	"zeron.prose.h1.size", "zeron.prose.h1.line",
	"zeron.prose.h2.size", "zeron.prose.h2.line",
	"zeron.prose.h3.size", "zeron.prose.h3.line",
	"zeron.prose.small.size", "zeron.prose.small.line",
}

function M.text_theme(size: number?): { [string]: any }?
	local body = size or M.text_size:get()
	local base = (ui.theme.get("font.size.md") :: number)
	if body == base then
		return nil
	end
	local scale = body / base
	local out: { [string]: any } = {}
	for _, token in SIZED do
		local v = ui.theme.get(token) :: number?
		if type(v) == "number" then
			local line = string.find(token, "line", 1, true) ~= nil
			out[token] = if line then math.floor(v * scale + 0.5) else math.floor(v * scale * 2 + 0.5) / 2
		end
	end
	return out
end

M.interface_font = ui.persist("interface_font", "")
M.code_font = ui.persist("code_font", "")

function M.font_theme(interface: string?, code: string?): { [string]: any }?
	local sans = interface or M.interface_font:get()
	local mono = code or M.code_font:get()
	if sans == "" and mono == "" then
		return nil
	end
	local out: { [string]: any } = {}
	if sans ~= "" then
		out["font.sans"] = `"{sans}"`
	end
	if mono ~= "" then
		out["font.mono"] = `"{mono}"`
	end
	return out
end

function M.code_family(): string
	local chosen = M.code_font:get()
	if chosen ~= "" then
		return chosen
	end
	local own = ui.theme.get("font.mono")
	return if type(own) == "string" and own ~= "" then own else "mono"
end

function M.interface_family(): string
	local chosen = M.interface_font:get()
	if chosen ~= "" then
		return chosen
	end
	local own = ui.theme.get("font.sans")
	return if type(own) == "string" and own ~= "" then own else "sans"
end

M.accented = ui.persist("accent_throughout", true)

function M.accented_theme(on: boolean?): { [string]: any }?
	if on == nil then
		on = M.accented:get()
	end
	if not on then
		return nil
	end
	return {
		["zeron.status.working"] = "$zeron.accented.ink",
		["zeron.status.dot.working"] = "$zeron.accented.ink",
		["zeron.editor.match"] = "$zeron.accented.find",
		["zeron.editor.match_current"] = "$zeron.accented.find_current",
		["zeron.composer.token.file"] = "$zeron.accented.ink",
		["zeron.prose.marker"] = "$zeron.accented.ink",
		["zeron.prose.quote_rail"] = "$zeron.accented.rail",
		["zeron.prose.code_wash"] = "$zeron.accented.code_wash",
	}
end

function M.accented_ink(own: any): () -> any
	return function(): any
		if M.accented:get() then
			return "$zeron.accented.ink"
		end
		return if type(own) == "function" then own() else own
	end
end

-- A token's value as the window wears it, for what has to read a colour
-- itself (a fade, a chart, a web page's overlay): `ui.theme.get` reads the
-- theme under the window's overrides, so it would answer the default accent.
local FOLLOWS_ACCENT = { ["zeron.accented.ink"] = "accent" }
function M.worn(token: string): any
	local over = M.window_theme()
	if over then
		for _ = 1, 6 do
			local v = over[token]
			if type(v) == "string" and string.sub(v, 1, 1) == "$" then
				token = string.sub(v, 2)
			elseif v ~= nil then
				return v
			elseif FOLLOWS_ACCENT[token] then
				token = FOLLOWS_ACCENT[token]
			else
				break
			end
		end
	end
	return ui.theme.get(token :: any)
end

-- What the main window wears over its theme (ds/palettes, worn by
-- ds/tokens): the text size,
-- the fonts chosen, an accent chosen over the theme's own, and the accent
-- throughout.
function M.window_theme(): { [string]: any }?
	local out: { [string]: any }? = nil
	for _, part in { M.text_theme(), M.font_theme(), M.theme(), M.accented_theme() } do
		if part then
			out = out or {}
			for k, v in part do
				(out :: any)[k] = v
			end
		end
	end
	local glass = material.glass_theme()
	if glass then
		out = out or {}
		for k, v in glass do
			(out :: any)[k] = v
		end
	end
	local solid = material.solid_theme()
	if solid then
		out = out or {}
		for k, v in solid do
			(out :: any)[k] = v
		end
	end
	return out
end

return M
