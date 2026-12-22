--!nonstrict
-- Real scene roots for the bench: each local design file converted to a
-- Vu design (engine/design_file), resolved, laid out (a stand-in shaper, as the file
-- tests use) and turned into the items the tab draws (engine/scene), with
-- the bundled local icons.
local J = require("./json")
local E = {
	DesignFile = require("../engine/design_file"),
	Resolve = require("../engine/resolve"),
	Layout = require("../engine/layout"),
	Scene = require("../engine/scene"),
	Text = require("../engine/text"),
	Icons = require("../engine/icons"),
}

E.Text.use(function(s: string, o: any)
	local lines, widest = 0, 0
	for line in string.gmatch(s .. "\n", "([^\n]*)\n") do
		lines += 1
		widest = math.max(widest, #line)
	end
	local w = widest * o.size * 0.55
	if o.width and w > o.width then
		lines += math.floor(w / o.width)
		w = o.width
	end
	return w, lines * o.line_height
end)

local M = {}

function M.build(fixtures: any, names: { string }): { { name: string, roots: { any }, items: number } }
	local out = {}
	for _, name in names do
		local doc = E.DesignFile.fromDesignFile(J.decode(fixtures[name]), { shader = function(n)
			return "still:" .. n
		end })
		local r = E.Resolve.new(doc, {})
		local roots = r:roots(doc)
		E.Icons.need(E.Icons.used(roots))
		E.Layout.run(roots)
		local list, items = {}, 0
		for i, root in roots do
			local nodes = E.Scene.items(root, { icons = E.Icons.get })
			items += #nodes
			table.insert(list, { id = root.id or tostring(i), v = 1, nodes = nodes })
		end
		table.insert(out, { name = name, roots = list, items = items })
	end
	return out
end

return M
