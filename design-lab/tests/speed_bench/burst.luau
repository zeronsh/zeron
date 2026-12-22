--!nonstrict
-- Fonts arriving: six faces load within 50 ms. Each `Draw.redraw_all()`
-- runs service_source's redrawer: every root copied and written, so the
-- board draws every root again and the canvas indexes the roots again.
--   luau harness/burst.luau -a ../before   (run by ../speed_bench.py)
local build = ...
local Stub = require("./stub")
local Scenes = require("./scenes")
local fixtures = require("../fx/all")
local Draw = require(build .. "/tab/draw")
local Model = require(build .. "/tab/model")
Stub.recording = false

local names = {}
for n in fixtures do
	table.insert(names, n)
end
table.sort(names)
local docs = Scenes.build(fixtures, names)
local function deep(v)
	if type(v) ~= "table" then
		return v
	end
	local o = {}
	for k, x in v do
		o[k] = deep(x)
	end
	return o
end
local list = {}
local items = 0
for copy = 1, 3 do
	for _, d in docs do
		for _, r in d.roots do
			local r2 = deep(r)
			r2.id = r.id .. "#" .. copy
			table.insert(list, r2)
			items += #r.nodes
		end
	end
end

-- The canvas's side: the index (made again when the roots change, from
-- parts kept weakly), the board's kept drawings by root table.
local parts = setmetatable({}, { __mode = "k" })
local ix = Model.index(list, parts)
local kept = {}
for _, r in list do
	kept[r] = true
end
local stats = { redraws = 0, roots_drawn = 0, draw_ms = 0, index_ms = 0 }
local function frame()
	-- (what changed: drawn again; then the index read once)
	local t0 = os.clock()
	local c = Stub.counter()
	local now = {}
	for _, r in list do
		if not kept[r] then
			Draw.draw_root(c, r, false)
			stats.roots_drawn += 1
		end
		now[r] = true
	end
	kept = now
	stats.draw_ms += (os.clock() - t0) * 1000
	t0 = os.clock()
	ix = Model.index(list, parts)
	stats.index_ms += (os.clock() - t0) * 1000
end
-- service_source.luau's redraw_all
table.insert(Draw.redrawers, function()
	stats.redraws += 1
	for i, r in list do
		local r2 = table.clone(r)
		r2.pics = (r.pics or 0) + 1
		list[i] = r2
	end
	frame()
end)

for _ = 1, 6 do
	Draw.redraw_all()
	Stub.advance(8)
end
Stub.advance(100)
print(string.format("%d roots, %d items: 6 faces -> %d full redraws, %d root draws, draw %.1f ms, index %.1f ms (script)", #list, items, stats.redraws, stats.roots_drawn, stats.draw_ms, stats.index_ms))
local _ = ix
