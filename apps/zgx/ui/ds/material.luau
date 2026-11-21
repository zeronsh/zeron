local prefers = require("@self/prefers")

local glass_tint = require("@self/glass_tint")

local M = {}

M.frosted = ui.persist("frosted", true)

M.blur = ui.shared("window.blur", nil :: number?)

function M.glass_theme(): { [string]: any }?
	local keep = glass_tint.clarity(M.blur:get())
	if keep >= 1 then
		return nil
	end
	local tint = ui.theme.get("glass.tint")
	local thicker = if tint == nil then nil else glass_tint.thicker(tostring(tint), keep)
	return if thicker then { background = thicker } else nil
end

function M.solid_theme(): { [string]: any }?
	if M.see_through() then
		return nil
	end
	local out: { [string]: any } = {
		["zeron.island.tint"] = "$zeron.menu.solid",
		["zeron.island.blur"] = 0,
	}
	if ui.theme.get("zeron.solid.secondary") ~= nil then
		out["text.secondary"] = "$zeron.solid.secondary"
		out["text.tertiary"] = "$zeron.solid.tertiary"
	end
	return out
end

local ok, shared = pcall(ui.shared, "system.reduced_transparency", false)
local system_solid: State<boolean>? = if ok then shared :: any else nil

local ok_blur, popups_blur = pcall(ui.shared, "system.popups_blur", true)
local menus_blur: State<boolean>? = if ok_blur then popups_blur :: any else nil

function M.see_through(): boolean
	return M.frosted:get() and not prefers.reduced_transparency:get() and not (system_solid ~= nil and system_solid:get())
end

function M.menus_see_through(): boolean
	return M.see_through() and not (menus_blur ~= nil and menus_blur:get() == false)
end

function M.pick(tint: string, solid: string): () -> string
	return function(): string
		return if M.see_through() then tint else solid
	end
end

-- The menus' blur, where the window sees through; none when opaque.
function M.frosted_blur(): () -> any
	return function(): any
		return if M.see_through() then "$zeron.menu.blur" else 0
	end
end

-- A settings card's fill (a group of rows, a git card, a plan).
function M.card(): () -> string
	return M.pick("$zeron.settings.tint", "$zeron.settings.card")
end

return M
