--!nonstrict
-- latency_patch.py, before and after, on the local the file format corpus. Run by
-- ../latency_test.py from its scratch folder:
--   luau harness/check.luau -a ../before ../after [check | time]
-- check: the patched index, snaps, guides and lifted rotate give what the
-- original does (exits non-zero on the first difference).
-- time: script time of each, with a fake canvas (the Luau side only).
local before, after, mode = ...
mode = mode or "check"
local Stub = require("./stub")
local Scenes = require("./scenes")
local fixtures = require("../fx/all")
local Draw = require(after .. "/tab/draw")
local M0 = require(before .. "/tab/model")
local M1 = require(after .. "/tab/model")
assert(M1.index_from and M1.snap_lines, "after: latency_patch not applied")
assert(not M0.index_from, "before: latency_patch applied")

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
-- Every document's roots, three copies with their own ids (one large
-- Design: about six times Workbook Studio).
local function big_roots(copies)
	local out, items = {}, 0
	for copy = 1, copies do
		for di, d in docs do
			-- (documents share ids: each copy of each its own, as one Design's are)
			local tag = "#" .. copy .. "." .. di
			for _, r in d.roots do
				local r2 = deep(r)
				r2.id = r.id .. tag
				for _, it in r2.nodes do
					it.id = it.id .. tag
					if it.p then
						it.p = it.p .. tag
					end
				end
				table.insert(out, r2)
				items += #r.nodes
			end
		end
	end
	return out, items
end

local failures = 0
local function fail(msg)
	failures += 1
	print("DIFFERENT: " .. msg)
	if failures > 20 then
		error("too many differences")
	end
end

local function same_index(a, b, what)
	if #a.order ~= #b.order then
		return fail(`{what}: order {#a.order} vs {#b.order}`)
	end
	for i, id in a.order do
		if b.order[i] ~= id then
			return fail(`{what}: order[{i}] {id} vs {b.order[i]}`)
		end
	end
	local na, nb = 0, 0
	for id, n in a.by do
		na += 1
		local m = b.by[id]
		-- (two builds make their own nodes: the same item, box and root)
		if not m or m.it ~= n.it or m.at ~= n.at or Stub.enc(m.bounds) ~= Stub.enc(n.bounds) or rawget(m, "turned") ~= rawget(n, "turned") then
			return fail(`{what}: by[{id}] differs`)
		end
	end
	for _ in b.by do
		nb += 1
	end
	if na ~= nb then
		return fail(`{what}: by sizes {na} vs {nb}`)
	end
	local ka, kb = 0, 0
	for parent, l in a.kids do
		ka += 1
		local m = b.kids[parent]
		if not m or #m ~= #l then
			return fail(`{what}: kids[{parent}] differs`)
		end
		for i, id in l do
			if m[i] ~= id then
				return fail(`{what}: kids[{parent}][{i}]`)
			end
		end
	end
	for _ in b.kids do
		kb += 1
	end
	if ka ~= kb then
		return fail(`{what}: kids keys {ka} vs {kb}`)
	end
	for id, n in a.by do
		if n.root ~= b.by[id].root then
			return fail(`{what}: {id}.root`)
		end
	end
end

local function rewrite(r)
	-- what a scene answer gives for an edited root: new tables throughout
	local r2 = deep(r)
	r2.v = (r.v or 0) + 1
	return r2
end

local function clock(f, reps)
	local all = {}
	for _ = 1, reps do
		-- (each run on a collected heap: one version's garbage isn't
		-- collected during the other's runs)
		collectgarbage("collect")
		local t0 = os.clock()
		f()
		table.insert(all, (os.clock() - t0) * 1000)
	end
	table.sort(all)
	return all[math.floor((#all + 1) / 2)]
end

local roots, items = big_roots(3)
print(`corpus: {#docs} documents, large Design {#roots} roots, {items} items`)

if mode == "check" then
	Stub.recording = true
	-- (1) The index after edits, against the full build each time.
	local cache1 = setmetatable({}, { __mode = "k" })
	local cache0 = setmetatable({}, { __mode = "k" })
	local list = table.clone(roots)
	local kept = M1.index_from(nil, list, cache1)
	same_index(kept.ix, M0.index(list, cache0), "first build")
	local seed = 7
	local function rnd(n)
		seed = (seed * 1103515245 + 12345) % 2147483648
		return seed % n + 1
	end
	local paths = { kept = 0, full = 0 }
	assert(kept.clean, "the large Design's ids should be unique")
	local steps = { one = 0, two = 0, picture = 0, reorder = 0, remove = 0, collide = 0, many = 0 }
	for step = 1, 120 do
		local kind = step % 8
		list = table.clone(list)
		if kind == 0 then
			local i = rnd(#list)
			list[i] = rewrite(list[i])
			steps.one += 1
		elseif kind == 1 then
			local a, b = rnd(#list), rnd(#list)
			list[a] = rewrite(list[a])
			list[b] = rewrite(list[b])
			steps.two += 1
		elseif kind == 2 then
			-- a picture decoded: the root table copied, its nodes kept
			local i = rnd(#list)
			local r2 = table.clone(list[i])
			r2.pics = (r2.pics or 0) + 1
			list[i] = r2
			steps.picture += 1
		elseif kind == 3 then
			local a, b = rnd(#list), rnd(#list)
			list[a], list[b] = list[b], list[a]
			steps.reorder += 1
		elseif kind == 4 then
			table.remove(list, rnd(#list))
			steps.remove += 1
		elseif kind == 5 then
			-- an edit that moves a layer to another Screen: two roots, ids moved
			local a, b = rnd(#list), rnd(#list)
			if a ~= b and #list[a].nodes > 1 then
				local ra, rb = rewrite(list[a]), rewrite(list[b])
				local it = table.remove(ra.nodes, #ra.nodes)
				it.p = rb.id
				table.insert(rb.nodes, it)
				list[a], list[b] = ra, rb
			end
			steps.one += 1
		elseif kind == 6 then
			-- a duplicate id in another root (an id collision: the full
			-- build), checked on a side branch, then the list goes on without it
			local a, b = rnd(#list), rnd(#list)
			local side = table.clone(list)
			local rb = rewrite(side[b])
			local copy = table.clone(side[a].nodes[#side[a].nodes])
			copy.p = rb.id
			table.insert(rb.nodes, copy)
			side[b] = rb
			local k2 = M1.index_from(kept, side, cache1)
			assert(k2.full and not k2.clean, "a collision rebuilds whole")
			same_index(k2.ix, M0.index(side, cache0), `step {step} collision`)
			steps.collide += 1
		else
			for _ = 1, math.floor(#list / 3) do
				local i = rnd(#list)
				list[i] = rewrite(list[i])
			end
			steps.many += 1
		end
		kept = M1.index_from(kept, list, cache1)
		if kept.full then
			paths.full += 1
		else
			paths.kept += 1
		end
		same_index(kept.ix, M0.index(list, cache0), `step {step} (kind {kind})`)
		-- (the full build's `root` on shared parts: check against a fresh one too)
		same_index(kept.ix, M0.index(list, nil), `step {step} fresh`)
	end
	print(`index: 120 edit steps match the full build (one/two roots {steps.one + steps.two}, pictures {steps.picture}, reorders {steps.reorder}, removals {steps.remove}, collisions {steps.collide}, many {steps.many}); {paths.kept} reused the last index, {paths.full} rebuilt it whole`)

	-- (2) Snaps and guides: every Screen's children and the top level.
	local ix = M0.index(roots, nil)
	local sets, moves = 0, 0
	local function try(ids)
		local T0 = M0.snap_targets(ix, ids, nil)
		local T1 = M1.snap_targets(ix, ids, nil)
		local b = ix.by[ids[1]].bounds
		sets += 1
		for j = -12, 12 do
			for _, zoom in { 0.25, 1, 3 } do
				local m = { b[1] + j * 1.37, b[2] - j * 0.71, b[3], b[4] }
				local thr = 5 / zoom
				local ax, ay = M0.snap_box(m, T0, thr, false, false)
				local bx, by = M1.snap_box(m, T1, thr, false, false)
				local cx, cy = M1.snap_box(m, T1, thr, j % 2 == 0, j % 3 == 0)
				local dx, dy = M0.snap_box(m, T0, thr, j % 2 == 0, j % 3 == 0)
				if ax ~= bx or ay ~= by or cx ~= dx or cy ~= dy then
					fail(`snap {ids[1]} j={j} zoom={zoom}: {ax},{ay} vs {bx},{by}`)
				end
				for _, mm in { m, { m[1] + ax, m[2] + ay, m[3], m[4] } } do
					local g0 = Stub.enc(M0.guides_for(mm, T0, zoom))
					local g1 = Stub.enc(M1.guides_for(mm, T1, zoom))
					if g0 ~= g1 then
						fail(`guides {ids[1]} j={j} zoom={zoom}`)
					end
				end
				moves += 1
			end
		end
		-- resize's lines: the original loop's
		local lx, ly = {}, {}
		local all = table.clone(T0.boxes)
		if T0.parent then
			table.insert(all, T0.parent)
		end
		for _, bb in all do
			for _, q in M0.xs_of(bb) do
				table.insert(lx, q)
			end
			for _, q in M0.ys_of(bb) do
				table.insert(ly, q)
			end
		end
		local rx, ry = M1.snap_lines(T1)
		if Stub.enc(lx) ~= Stub.enc(rx) or Stub.enc(ly) ~= Stub.enc(ry) then
			fail(`resize lines {ids[1]}`)
		end
	end
	for parent, l in ix.kids do
		if #l > 0 and (parent == "" or #l >= 3) then
			try({ l[1] })
			if #l > 2 then
				try({ l[math.floor(#l / 2)], l[#l] })
			end
		end
	end
	print(`snap: {sets} target sets, {moves} positions x 2 axes modes, snaps and guides as before; resize lines as before`)

	-- (3) Rotate lifted: the layer's commands drawn over the Screen without
	-- it are the commands it had in the Screen turned live (same paths,
	-- same paints), and the rest of the Screen is unchanged.
	local checked, text_cbox = 0, 0
	for _, d in docs do
		for _, r in d.roots do
			for k = 2, math.min(#r.nodes, 40), 7 do
				local it = r.nodes[k]
				local id = it.id
				local map = Draw.rotation(17, it.box.x + it.box.w / 2, it.box.y + it.box.h / 2)
				local c, whole, hidden, lifted
				c, whole = Stub.recorder()
				Draw.draw_root(c, r, { v = r.v, maps = { [id] = map }, boxes = {} })
				c, hidden = Stub.recorder()
				Draw.draw_root(c, r, { v = r.v, hide = { [id] = true } })
				-- the lifted item, as canvas.luau's lift_item and draw_item make it
				local slice = table.move(r.nodes, k, k + (it.n or 0), 1, {})
				local cl, op0 = {}, 1
				local byid = {}
				for _, x in r.nodes do
					byid[x.id] = x
				end
				local p = byid[it.p or ""]
				while p do
					op0 *= p.op or 1
					if p.clip then
						table.insert(cl, 1, p)
					end
					p = byid[p.p or ""]
				end
				c, lifted = Stub.recorder()
				for _, q in cl do
					local path = Draw.shape_path(q, Draw.local_map(q), 0)
					if path then
						c:clip(path)
					end
				end
				Draw.draw_root(c, { id = id, nodes = slice, op0 = op0, live = { maps = { [id] = map } } })
				-- multiset: whole == hidden + lifted's own (clip wrappers aside)
				local count = {}
				for _, l in whole do
					count[l] = (count[l] or 0) + 1
				end
				for _, l in hidden do
					count[l] = (count[l] or 0) - 1
				end
				for _, l in lifted do
					if string.sub(l, 1, 5) ~= "clip " and l ~= "restore" then
						count[l] = (count[l] or 0) - 1
					end
				end
				local ok = true
				for l, v in count do
					if v ~= 0 and string.sub(l, 1, 5) ~= "clip " and l ~= "restore" then
						if string.sub(l, 1, 5) == "text " then
							-- (a text under a clip gets the clip's box in its
							-- Screen, which can trim lines out of view)
							text_cbox += 1
						else
							ok = false
							fail(`rotate {d.name} {id}: {v} x {string.sub(l, 1, 120)}`)
							break
						end
					end
				end
				if ok then
					checked += 1
				end
			end
		end
	end
	print(`rotate: {checked} layers drawn lifted with the same paths and paints as turned in their Screen ({text_cbox} text commands differ only by the clip box their Screen gives)`)
	if failures > 0 then
		error(`{failures} differences`)
	end
	print("OK")
	return
end

-- time ---------------------------------------------------------------------------
Stub.recording = false
print("index after an edit answer (one root rewritten), median ms")
for _, copies in { 1, 3 } do
	local list = big_roots(copies)
	local n = 0
	for _, r in list do
		n += #r.nodes
	end
	local c0 = setmetatable({}, { __mode = "k" })
	local c1 = setmetatable({}, { __mode = "k" })
	M0.index(list, c0)
	local kept = M1.index_from(nil, list, c1)
	local k = 0
	local l0, l1 = table.clone(list), table.clone(list)
	local t0 = clock(function()
		k += 1
		local i = k % #l0 + 1
		local r2 = table.clone(l0[i])
		r2.nodes = table.clone(r2.nodes)
		l0[i] = r2
		M0.index(l0, c0)
	end, 41)
	k = 0
	local t1 = clock(function()
		k += 1
		local i = k % #l1 + 1
		local r2 = table.clone(l1[i])
		r2.nodes = table.clone(r2.nodes)
		l1[i] = r2
		kept = M1.index_from(kept, l1, c1)
	end, 41)
	local k2 = 0
	local tp0 = clock(function()
		k2 += 1
		local i = k2 % #l0 + 1
		local r2 = table.clone(l0[i])
		r2.pics = k2
		l0[i] = r2
		M0.index(l0, c0)
	end, 41)
	local tp1 = clock(function()
		k2 += 1
		local i = k2 % #l1 + 1
		local r2 = table.clone(l1[i])
		r2.pics = k2
		l1[i] = r2
		kept = M1.index_from(kept, l1, c1)
	end, 41)
	print(string.format("  %3d roots %6d items: edit  before %7.3f  after %7.3f", #list, n, t0, t1))
	print(string.format("  %3d roots %6d items: picture/font redraw  before %7.3f  after %7.3f", #list, n, tp0, tp1))
end

local ix = M0.index(roots, nil)
print("snapping per pointer move (snap_box + guides_for), median ms")
local function per_move(ids, label)
	local T0 = M0.snap_targets(ix, ids, nil)
	local T1 = M1.snap_targets(ix, ids, nil)
	local b = ix.by[ids[1]].bounds
	local j = 0
	local function run(Mx, T)
		return clock(function()
			j += 1
			local m = { b[1] + (j % 50) * 0.7, b[2] + (j % 30) * 0.3, b[3], b[4] }
			Mx.snap_box(m, T, 5, false, false)
			Mx.guides_for(m, T, 1)
		end, 401)
	end
	local a = run(M0, T0)
	-- (the first move makes the lines: counted in the median's runs)
	local z = run(M1, T1)
	print(string.format("  %-34s targets %4d  before %6.3f  after %6.3f", label, #T0.boxes, a, z))
end
local most, mn = nil, 0
for parent, l in ix.kids do
	if parent ~= "" and #l > mn then
		most, mn = parent, #l
	end
end
per_move({ ix.kids[most][1] }, "a child among the most siblings")
per_move({ ix.kids[""][1] }, "a Screen among every Screen")

print("rotate per pointer move: drawn per move (Luau side, commands)")
local function biggest(list)
	local r0 = list[1]
	for _, r in list do
		if #r.nodes > #r0.nodes then
			r0 = r
		end
	end
	return r0
end
local by_size = table.clone(docs)
table.sort(by_size, function(a, b)
	return a.items > b.items
end)
for k = 1, math.min(3, #by_size) do
	local r = biggest(by_size[k].roots)
	local it = r.nodes[2]
	local slice = table.move(r.nodes, 2, 2 + (it.n or 0), 1, {})
	local cmds0, cmds1 = 0, 0
	local deg = 0
	local a = clock(function()
		deg += 1
		local c, n = Stub.counter()
		Draw.draw_root(c, r, { v = r.v, maps = { [it.id] = Draw.rotation(deg, 50, 50) }, boxes = {} })
		cmds0 = n.total
	end, 201)
	local z = clock(function()
		deg += 1
		local c, n = Stub.counter()
		Draw.draw_root(c, { id = it.id, nodes = slice, op0 = 1, live = { maps = { [it.id] = Draw.rotation(deg, 50, 50) } } })
		cmds1 = n.total
	end, 201)
	print(string.format("  %-22s Screen %4d items: before %6.3f ms %4d cmds   after %6.3f ms %4d cmds", by_size[k].name, #r.nodes, a, cmds0, z, cmds1))
end
