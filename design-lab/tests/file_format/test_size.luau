--!nonstrict
-- How much a converted design weighs against its source (the kept
-- originals), and that ids made for two different examples don't meet.
local L = require("./lib")
local fixtures = require((...) .. "/all")
for _, name in { "doc_demo", "doc_shadcn", "doc_heroui", "ex_liquid_glass" } do
	local src = L.J.decode(fixtures[name])
	local d = L.DesignFile.fromDesignFile(src, { shader = function(n) return "still:" .. n end })
	local a, b = #L.J.encode(src), #L.J.encode(d)
	print(string.format("  %-20s source %8d B  design %8d B  (+%.1f%%)", name, a, b, (b - a) / a * 100))
	L.check(b < a * 1.35, name .. ": kept originals stay small (under +35%)")
end
local ids, clash = {}, 0
for _, name in { "ex_aurora", "ex_chrome", "ex_silk", "ex_glass_lens" } do
	local d = L.DesignFile.fromDesignFile(L.J.decode(fixtures[name]))
	L.walk(d.children, function(n)
		if ids[n.id] then
			clash += 1
		end
		ids[n.id] = true
	end)
end
L.check(clash == 0, "different examples get different ids (" .. clash .. " shared)")
L.done("size")
