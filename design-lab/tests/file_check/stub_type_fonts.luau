--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Stand-in for lane 09's engine/type_fonts.luau (reports/09-contract.md),
-- used only when the assembled plugin has none: every `font:` style of
-- doc.fonts is held in the font store and bundles as fonts/<Family>-<w>.ttf.
local M = {}
M.calls = 0
function M.bundle(_did: string, doc: any): { any }
	M.calls += 1
	local out = {}
	local fonts = if type(doc) == "table" then (doc.fonts or (doc[SavedNames.KEY] and doc[SavedNames.KEY].extra and doc[SavedNames.KEY].extra.fonts)) else nil
	for _, font in (if type(fonts) == "table" then fonts else {}) do
		for _, style in (if type(font.styles) == "table" then font.styles else {}) do
			if type(style.url) == "string" and style.url:match("^font:") then
				local w = tonumber(style.weight) or 400
				table.insert(out, { path = `fonts/{font.name:gsub("%s", "")}-{w}.ttf`, base64 = "AAEAAAAKAIAAAwAgT1MvMg==",
					family = font.name, weight = w, italic = style.italic == true, license = "OFL" })
			end
		end
	end
	return out
end
return M
