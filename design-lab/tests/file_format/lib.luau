--!nonstrict
-- Shared helpers for the format tests.
local J = require("./json")
local E = "../../build/design-lab/engine/"
local M = {
	J = J,
	DesignFile = require("../../build/design-lab/engine/design_file"),
	Resolve = require("../../build/design-lab/engine/resolve"),
	Layout = require("../../build/design-lab/engine/layout"),
	Scene = require("../../build/design-lab/engine/scene"),
	Text = require("../../build/design-lab/engine/text"),
	U = require("../../build/design-lab/engine/util"),
}
local _ = E

-- a stand-in shaper: ~0.55em per character, lines by "\n"
M.Text.use(function(s: string, o: any)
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

local failed, passed = 0, 0
function M.check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end
function M.done(name: string)
	print(`{name}: {passed} passed, {failed} failed`)
	if failed > 0 then
		error("failures", 0)
	end
end

-- through JSON, as zeron.db stores a design
function M.stored(v: any): any
	return J.decode(J.encode(v))
end

-- Paths where two values differ (at most `max`).
function M.diff(a: any, b: any, max: number?): { string }
	local out = {}
	max = max or 10
	local function walk(x, y, path)
		if #out >= max then
			return
		end
		if type(x) ~= "table" or type(y) ~= "table" then
			if x ~= y then
				table.insert(out, `{path}: {J.encode(x):sub(1, 120)} ~= {J.encode(y):sub(1, 120)}`)
			end
			return
		end
		for k, v in x do
			walk(v, y[k], path .. "." .. tostring(k))
		end
		for k, v in y do
			if x[k] == nil then
				walk(nil, v, path .. "." .. tostring(k))
			end
		end
	end
	walk(a, b, "")
	return out
end

-- Every node of a Vu doc (children only).
function M.walk(l: any, f: (any, any?) -> ())
	local function go(list, parent)
		for _, n in (list or {}) do
			if type(n) == "table" then
				f(n, parent)
				go(n.children, n)
			end
		end
	end
	go(l, nil)
end

-- The Vu pipeline over a design: resolve, lay out, scene. Returns the
-- resolver problems and the number of drawn items.
function M.draw(doc: any): ({ any }, number)
	local r = M.Resolve.new(doc, {})
	local roots = r:roots(doc)
	M.Layout.run(roots)
	local items = 0
	for _, root in roots do
		items += #M.Scene.items(root, { icons = function() return nil end })
	end
	return r.problems, items
end

return M
