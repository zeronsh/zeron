--!nonstrict
-- Script time of the board's drawing on the local the file format corpus, with a fake
-- canvas (no Rust calls: the numbers are the Luau side alone). Run by
-- ../speed_bench.py, from its scratch folder:
--   luau harness/bench.luau -a ../before [time | dump]
-- dump: every command drawn, as text (two builds' must be equal).
local build, mode = ...
mode = mode or "time"
local Stub = require("./stub")
local Scenes = require("./scenes")
local fixtures = require("../fx/all")
local Draw = require(build .. "/tab/draw")
local Model = require(build .. "/tab/model")

local names = {}
for n in fixtures do
	table.insert(names, n)
end
table.sort(names)
local docs = Scenes.build(fixtures, names)
-- the largest documents first
local by_size = table.clone(docs)
table.sort(by_size, function(a, b)
	return a.items > b.items
end)

-- One big Design as well: every document's roots side by side (3 copies:
-- about Workbook Studio's size), each copy its own tables.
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
local big = { name = "all x3", roots = {}, items = 0 }
for copy = 1, 3 do
	for _, d in docs do
		for _, r in d.roots do
			local r2 = deep(r)
			r2.id = r.id .. "#" .. copy
			table.insert(big.roots, r2)
			big.items += #r.nodes
		end
	end
end

if mode == "dump" then
	Stub.recording = true
	for _, d in docs do
		for _, r in d.roots do
			for pass = 1, 2 do
				local c, out = Stub.recorder()
				Draw.draw_root(c, r, false)
				print(`== {d.name} {r.id} pass {pass} ({#out})`)
				for _, l in out do
					print(l)
				end
			end
		end
	end
	-- A live paint and a live text, drawn twice each.
	local r = by_size[1].roots[1]
	local fid, tid
	for _, it in r.nodes do
		if not fid and it.fill and it.t ~= "text" then
			fid = it.id
		end
		if not tid and it.t == "text" then
			tid = it.id
		end
	end
	for pass = 1, 2 do
		local c, out = Stub.recorder()
		Draw.draw_root(c, r, { v = r.v, paints = { [fid] = { fill = { { k = "solid", color = "#ff0000ff" } } } } })
		print(`== live paint pass {pass} ({#out})`)
		for _, l in out do
			print(l)
		end
		c, out = Stub.recorder()
		Draw.draw_root(c, r, { v = r.v, texts = { [tid] = "typed words" } })
		print(`== live text pass {pass} ({#out})`)
		for _, l in out do
			print(l)
		end
	end
	return
end

Stub.recording = false
-- best and median of `reps` runs (ms)
local function clock_ms(f, reps)
	local all = {}
	for _ = 1, reps do
		local t0 = os.clock()
		f()
		table.insert(all, (os.clock() - t0) * 1000)
	end
	table.sort(all)
	return all[1], all[math.floor((#all + 1) / 2)]
end

local function draw_all(d)
	local c = Stub.counter()
	for _, r in d.roots do
		Draw.draw_root(c, r, false)
	end
end

-- (1) A whole Design drawn (open, a font arriving: every root again).
print("board: every root drawn")
local shown = { big }
for k = math.min(4, #by_size), 1, -1 do
	table.insert(shown, 1, by_size[k])
end
for _, d in shown do
	-- (first: on fresh tables; then the same tables again)
	local first = clock_ms(function()
		draw_all(d)
	end, 1)
	local best, mean = clock_ms(function()
		draw_all(d)
	end, 31)
	print(string.format("  %-20s items %6d  first %7.2f ms  again best %7.2f median %7.2f ms", d.name, d.items, first, best, mean))
end

-- (2) A live paint (a colour picker's knob): its whole Screen each move.
local function biggest(d)
	local r0 = d.roots[1]
	for _, r in d.roots do
		if #r.nodes > #r0.nodes then
			r0 = r
		end
	end
	return r0
end
print("live: one Screen drawn again per move")
for k = 1, math.min(3, #by_size) do
	local d = by_size[k]
	local r = biggest(d)
	local fid
	for _, it in r.nodes do
		if it.fill and it.t ~= "text" then
			fid = it.id
			break
		end
	end
	local k = 0
	local best, mean = clock_ms(function()
		k += 1
		local c = Stub.counter()
		Draw.draw_root(c, r, { v = r.v, paints = { [fid] = { fill = { { k = "solid", color = string.format("#%02x0000ff", k % 256) } } } } })
	end, 201)
	print(string.format("  %-20s screen items %5d  per move best %6.3f median %6.3f ms", d.name, #r.nodes, best, mean))
end

-- (3) The overlay's per-frame scan for agents at work (wip), all nodes.
print("overlay: a pan frame's scan for wip nodes")
local cache = setmetatable({}, { __mode = "k" })
local ix = Model.index(big.roots, cache)
local best = clock_ms(function()
	local n = 0
	for _ = 1, 100 do
		for _, id in ix.order do
			local nd = ix.by[id]
			if nd.it.wip then
				n += 1
			end
		end
	end
end, 5)
print(string.format("  %d nodes: %.4f ms per frame (original loop)", #ix.order, best / 100))
local Speed = Draw.speed
if Speed and Speed.wip_ids then
	local best2 = clock_ms(function()
		local n = 0
		for _ = 1, 100 do
			for _, id in Speed.wip_ids(ix) do
				local nd = ix.by[id]
				if nd.it.wip then
					n += 1
				end
			end
		end
	end, 5)
	print(string.format("  %d nodes: %.4f ms per frame (memoized by index)", #ix.order, best2 / 100))
end
