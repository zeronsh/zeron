--!nonstrict
-- Stand-in for lane 14's engine/linked.luau (reports/14-contract.md), used
-- only when the assembled plugin has none: Pen imports by alias from the
-- design's linked libraries.
local M = {}
function M.pen_imports(doc: any): { [string]: string }
	local out = {}
	for _, lib in (if type(doc) == "table" and type(doc.libraries) == "table" then doc.libraries else {}) do
		if type(lib) == "table" and lib.src == "pen" and type(lib.prefix) == "string" and type(lib.uri) == "string" then
			out[lib.prefix] = lib.uri
		end
	end
	return out
end
return M
