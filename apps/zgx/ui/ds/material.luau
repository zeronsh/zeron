-- How Zeron's surfaces stand: frosted (the window's glass; menus over the
-- platform's frosted material) or opaque (solid colours throughout). One
-- setting for the whole app, kept across launches.
--
-- `material.frosted` is the setting (what Settings → Appearance switches).
-- What draws reads `material.see_through()`: frosted, unless the system
-- asks for no transparency (macOS's Reduce transparency; Windows'
-- Transparency effects off, which the host reports, src/transparency.rs),
-- when every glass turns solid whatever the setting says.

local prefers = require("@self/prefers")

local glass_tint = require("@self/glass_tint")

local M = {}

M.frosted = ui.persist("frosted", true)
-- Energy saving: opaque surfaces while active, unless transparency is kept.
M.energy_opaque = nil :: State<boolean>?

-- How much the desktop blurs behind the window's glass, in points, where
-- the app can tell (Hyprland, by its blur settings: src/desktop_blur.rs);
-- nil elsewhere (macOS's glass is a 60-point blur).
M.blur = ui.shared("window.blur", nil :: number?)

-- The window's glass where the desktop blurs less than macOS's: the tint
-- (`background`) more opaque, so what is behind the window shows as colour
-- and not as a sharp picture (ds/glass_tint); nil where the theme's own
-- suits.
function M.glass_theme(): { [string]: any }?
	local keep = glass_tint.clarity(M.blur:get())
	if keep >= 1 then
		return nil
	end
	local tint = ui.theme.get("glass.tint")
	local thicker = if tint == nil then nil else glass_tint.thicker(tostring(tint), keep)
	return if thicker then { background = thicker } else nil
end

-- What a theme wears where nothing shows through: the islands' solid fill,
-- and, for a theme whose glass tones would all but vanish on its solid
-- window (`zeron.solid`), muted text that holds. Nil over glass. (The page
-- and sidebar keep the theme's own fill and edge.)
function M.solid_theme(): { [string]: any }?
	if M.see_through() then
		return nil
	end
	-- The islands' glass (ds/island) turns to the menus' solid fill,
	-- unblurred: by its tokens, so an island the engine animates (the title
	-- bar's, sliding in and out of full screen) runs no script per frame.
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

-- Windows' Transparency effects off (zgx reports macOS's alone, as
-- `ui.prefers.reduced_transparency`). (Shared with plugins, which borrow
-- the design system, to read; a host that doesn't share it, none.)
local ok, shared = pcall(ui.shared, "system.reduced_transparency", false)
local system_solid: State<boolean>? = if ok then shared :: any else nil

-- Whether a popup's glass can blur what's under it (the host's word,
-- src/transparency.rs: not on Windows, where zgx's popup windows have no
-- system backdrop). Unknown, it can.
local ok_blur, popups_blur = pcall(ui.shared, "system.popups_blur", true)
local menus_blur: State<boolean>? = if ok_blur then popups_blur :: any else nil

-- Whether glass shows what's behind it: read where a surface picks its
-- tint and blur, in a binding (it follows the setting and the system).
function M.see_through(): boolean
	return M.frosted:get() and not prefers.reduced_transparency:get() and not (system_solid ~= nil and system_solid:get())
		and not (M.energy_opaque ~= nil and M.energy_opaque:get())
end

-- The same for the menus' glass (ds/glass `menu`: menus, popovers, tooltips,
-- hover cards, toasts), which stands in popups of its own: solid, too,
-- where a popup can't blur (translucent with nothing blurred, what's behind
-- shows through sharp).
function M.menus_see_through(): boolean
	return M.see_through() and not (menus_blur ~= nil and menus_blur:get() == false)
end

-- A fill that follows `see_through()`: `tint` frosted, `solid` opaque (`bg =
-- material.pick("$zeron.settings.tint", "$zeron.settings.card")`).
function M.pick(tint: string, solid: string): () -> string
	return function(): string
		return if M.see_through() then tint else solid
	end
end

return M
