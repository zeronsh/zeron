--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Stand-in for lane 14's engine/linked.luau (reports/14-contract.md), used
-- only when the assembled plugin has none: the reference editor imports by alias from the
-- design's linked libraries.
local M = {}
function M.design_file_imports(doc: any): { [string]: string }
	local out = {}
	for _, lib in (if type(doc) == "table" and type(doc.libraries) == "table" then doc.libraries else {}) do
		if type(lib) == "table" and lib.src == SavedNames.KEY and type(lib.prefix) == "string" and type(lib.uri) == "string" then
			out[lib.prefix] = lib.uri
		end
	end
	return out
end
return M
