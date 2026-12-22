--!nonstrict
-- The board's stack of parts over its edits (tab/gpu.luau): an edit that leaves the cutting alone unmounts nothing,
-- and whatever an edit does, the board shows what one drawn fresh from the same roots shows.
--   T=build/design-lab/tab; luau design-lab/tests/stack_test.luau -a "$(cat $T/gpu.luau)" "$(cat $T/roots.luau)"
-- Stand-ins for zgx, kept to what the stack relies on: a canvas draws an item again only if it was written, writes
-- outside a batch run what reads them at once, a batch runs the key before the canvases, and a new key builds anew.
local gpu_src, roots_src = ...
assert(gpu_src and roots_src, "pass tab/gpu.luau and tab/roots.luau")
local tab = "../build/design-lab/tab/"

local checks, failed, quiet = 0, 0, false
local function ok(cond, what)
	checks += 1
	if not cond then
		failed += 1
		if not quiet then
			print("FAIL " .. what)
		end
	end
end

-- Everything in a value, as text; functions as what they give now.
local function show(v, seen)
	if type(v) == "function" then
		return show(v(), seen)
	end
	if type(v) ~= "table" then
		return if type(v) == "number" then string.format("%.4f", v) else tostring(v)
	end
	local keys = {}
	for k in v do
		table.insert(keys, k)
	end
	table.sort(keys, function(a, b) return tostring(a) < tostring(b) end)
	local out = {}
	for _, k in keys do
		table.insert(out, tostring(k) .. "=" .. show(v[k], seen))
	end
	return "{" .. table.concat(out, ",") .. "}"
end

local building = nil -- the build running: what it starts goes when what it built goes
local drawing = 0 -- inside a canvas's draw: no state may be set there, nothing compiled, nothing asked for
local queue, batching, hooks = {}, false, {}
local one_bitmap, one_program, masks_held = nil, false, nil
-- Pictures an effect works on: held back while `captures_held` is a list, none come while `captures_fail`. Each
-- says what it was made from, and `captured` holds those still in use.
local captures_held, captures_fail, captured = nil, false, setmetatable({}, { __mode = "k" })
local function calm(what)
	if drawing > 0 then
		error(what .. " while drawing", 0)
	end
end
local function state(x)
	local s = {}
	function s.peek() return x end
	function s.get() return x end
	function s.set(_, v)
		calm("a state set")
		x = v
		for _, f in hooks[s] or {} do f() end
	end
	function s.set_key(_, k, v)
		calm("a state set")
		x = table.clone(x)
		if type(k) == "table" then
			x[k[1]] = table.clone(x[k[1]])
			x[k[1]][k[2]] = v
		else
			x[k] = v
		end
		for _, f in hooks[s] or {} do f() end
	end
	return s
end
local programs, timers, canvases, named = 0, {}, nil, {}
local ui
ui = {
	state = function(k, x) named[k] = named[k] or state(x) return named[k] end,
	use_state = state,
	shader = function(code) calm("a shader compiled") programs += 1 return if one_program then "program" else "program " .. code end,
	layer_shader = function(code) calm("a shader compiled") programs += 1 return if one_program then "program" else "program " .. code end,
	on_cleanup = function() end,
	after = function(_, f) calm("a timer started") table.insert(timers, { f = f, of = building }) end,
	presence = function(get, build) return { get = get, build = build } end,
	div = function(x) return x end,
	image = function(x) return { image = x } end,
	computed = function(f) local c = { get = f, peek = f } if canvases then canvases.computed = c end return c end,
	canvas = function(x) local c = { canvas = x } if canvases then table.insert(canvases, c) end return c end,
	render_canvas = function(of)
		calm("a picture asked for")
		return { after = function(_, good, bad)
			local function give() if captures_fail then bad() else good(of) end end
			if captures_held then table.insert(captures_held, give) else give() end
		end }
	end,
	decode_image = function(png) return { after = function(_, good) local p = { of = png } captured[p] = true good(p) end } end,
}
local frames = {}
local motion = { playing = true, speed = 1 }
function motion.watch(st, sp) motion.st, motion.sp = st, sp end
function motion.elapsed() return 1 end
function motion.has_live(list)
	for _, r in list do
		for _, it in r.nodes do
			for _, p in it.fill or {} do if p.live then return true end end
		end
	end
	return false
end
-- (for a gpu.luau that leaves some live fills to the canvas itself: which ids, and whether a board has no others)
local natives = {}
function motion.native(id) return natives[id] == true end
function motion.all_native(list)
	local any = false
	for _, r in list do
		for _, it in r.nodes do
			for _, p in it.fill or {} do
				if p.live then
					if not natives[p.live] then return false end
					any = true
				end
			end
		end
	end
	return any
end
function motion.mask(text, glyph, done)
	calm("a mask asked for")
	local function give() done(if one_bitmap then one_bitmap else { w = 10, h = 10, of = (if glyph then "g:" else "m:") .. (text or "") }, text ~= "Legacy") end
	if masks_held then table.insert(masks_held, give) else give() end
end
function motion.board(f, ...) f(...) end
-- (asked once a plan, so counted as the plans made)
local plans = 0
local speed = require(tab .. "speed")
local is_large = speed.large
function speed.large(list) plans += 1 return is_large(list) end
local timeline = require(tab .. "timeline")
timeline.use({ ui = ui })
-- What a root looks like: its nodes, a streamed fill with its frame, and what a drag shows of it. A picked fill, stroke or
-- icon is put on whatever copy of the layer is given, as tab/draw.luau does.
local draws = 0
local draw = { listeners = {}, images = {} }
for k, v in require(tab .. "draw") do if k == "apply" or k == "local_map" then draw[k] = v end end
function draw.draw_root(c, root, live)
	draws += 1
	local live_of = if live and (live.v == nil or live.v == root.v) then live else nil
	table.insert(c, root.id .. ":")
	for _, it in root.nodes do
		if it.hidden then continue end
		local look = live_of and live_of.paints and live_of.paints[it.id] or {}
		local fills = {}
		for _, p in look.fill or it.fill or {} do table.insert(fills, show(p) .. (if p.live then "@" .. (frames[p.live] or 0) else "")) end
		local moved = {}
		for _, k in { "hide", "maps", "boxes", "shapes", "texts" } do moved[k] = live_of and live_of[k] and live_of[k][it.id] or nil end
		moved.more = look.more
		table.insert(c, show({ it.id, it.box, it.clip or false, it.text or false, look.stroke or it.stroke or false, it.shape or false, fills,
			look.icon or it.icon or false, it.op or 1, it.fx or false, moved }))
	end
end

local function load(src, requires)
	local f = assert(loadstring(src))
	setfenv(f, setmetatable({ ui = ui, show = show, print = function() end, require = function(id)
		local r = requires and requires[id]
		return if r ~= nil then r else require(tab .. id:sub(3))
	end }, { __index = getfenv() }))
	return f()
end
local Roots = load(roots_src)
local function stack_of(src)
	return load(src, { ["./pointer"] = { ui = ui }, ["./motion"] = motion, ["./timeline"] = timeline, ["./draw"] = draw, ["./backdrop"] = load(
		[[return function(ui, src, done)
		local under = {}
		for i = 1, src.at - 1 do table.insert(under, show(src.root.nodes[i])) end
		ui.render_canvas(table.concat(under, " ")):after(done, function() done(nil) end)
	end]]) })
end
local G = stack_of(gpu_src)

-- A board on screen. `mounts`: how often its stack was built; `blank`: Screens that had a drawing and lost it
-- while they were still on the board.
-- `opts.beside`: another board, whose roots this one shows too.
local function hook(s, f)
	hooks[s] = hooks[s] or {}
	table.insert(hooks[s], f)
end
local function board(list, opts)
	opts = opts or {}
	local b = { mounts = 0, blank = 0, keys = 0, view = opts.view or state({ x = 10, y = 20, zoom = 2 }), native = {} }
	local made = {}
	if opts.beside then
		b.roots, made = opts.beside.roots, opts.beside.made
	else
		ui.use_state = function(x) local s = state(x) table.insert(made, s) return s end
		b.roots = Roots.new()
		ui.use_state = state
		b.roots:set(list)
	end
	b.made = made
	local roots, items, revs = b.roots, made[1], made[2]
	local spec = { id = "b", view = b.view, w = function() return 1000 end, h = function() return 800 end, each = roots.items,
		draw_item = function(c, item) local r = roots:full(item) if r then draw.draw_root(c, r, item.live or false) end end }
	local states = {}
	ui.use_state = function(x) local s = state(x) table.insert(states, s) return s end
	roots.opening = opts.opening
	local node = G.board(spec, roots, b.native, "d")
	if opts.opening then b.covered, node = node[1].get, node[2] end
	ui.use_state = state
	local key, tree, shown = nil, nil, {}
	local function guarded(f, ...)
		drawing += 1
		local good, why = pcall(f, ...)
		drawing -= 1
		if not good then error(why, 0) end
	end
	local function draw_canvas(c, whole_too)
		local x = c.canvas
		if x.draw then
			if c.drawn and not whole_too then return end
			local out = {}
			guarded(x.draw, out)
			c.drawn = out
			return
		end
		local last, out = c.kept or {}, {}
		c.kept, c.ids = {}, {}
		local had = c.had or {}
		c.had = {}
		for _, item in x.each:peek() do
			local d = last[item]
			if not d then
				d = {}
				guarded(x.draw_item, d, item)
			end
			c.kept[item] = d
			c.had[item.id] = #d > 0
			if had[item.id] and #d == 0 then b.blank += 1 end
			for _, v in d do table.insert(out, v) end
		end
		c.drawn = out
	end
	local function run_key()
		local k = node.get()
		b.keys += 1
		if k ~= key then
			key = k
			b.mounts += 1
			if b.built then b.built.gone = true end
			canvases, b.built = {}, {}
			building = b.built
			tree = node.build(k)
			building = nil
			shown, canvases = canvases, nil
			shown.was = shown.computed and show(shown.computed:get())
			for _, c in ipairs(shown) do draw_canvas(c, true) end
		end
	end
	local function run_canvases(whole_too)
		local now = shown.computed and show(shown.computed:get()) -- (read by the parts drawn in one go)
		if now ~= shown.was then shown.was, whole_too = now, true end
		for _, c in ipairs(shown) do draw_canvas(c, whole_too) end
	end
	local due, running = {}, false
	local function run() -- (a write from inside a build waits for the build's end)
		if running then return end
		running = true
		while next(due) do
			local now = due
			due = {}
			if now.key then run_key() end
			if now.items or now.roots then run_canvases(now.roots) end
		end
		running = false
	end
	b.run = run
	function b.batch(f)
		batching = true
		f()
		batching = false
		run()
		for _, other in opts.beside and { opts.beside } or b.others or {} do other.run() end
	end
	if opts.beside then opts.beside.others = { b } end
	hook(items, function() due.items, due.key = true, true if batching then return end
		-- (out of a batch the canvases' own write comes before the list's: roots.luau writes the item first)
		due.items = nil run_canvases(false) run() end)
	hook(revs, function() due.roots, due.key = true, true if not batching then run() end end)
	for _, s in states do hook(s, function() due.key = true if not batching then run() end end) end
	function b.pass()
		while #timers > 0 do
			local t = table.remove(timers, 1)
			if not (t.of and t.of.gone) then t.f() end
		end
	end
	function b.key() return key end
	function b.canvases() return shown end
	function b.again() due.key = true run() end
	function b.draw_now() run_canvases(false) end
	function b.picture()
		local function walk(n)
			if type(n) == "function" then return walk(n()) end
			if type(n) ~= "table" then return show(n) end
			if n.canvas then return "[" .. tostring(n.canvas.id) .. " " .. table.concat(n.drawn, " ") .. "]" end
			local keys, out = {}, {}
			for k in n do table.insert(keys, k) end
			table.sort(keys, function(x, y) return tostring(x) < tostring(y) end)
			for _, k in keys do table.insert(out, tostring(k) .. "=" .. walk(n[k])) end
			return "{" .. table.concat(out, ",") .. "}"
		end
		return walk(tree)
	end
	function b.at(id) for i, r in roots:peek() do if r.id == id then return i end end error("no " .. id) end
	-- `f` on a copy of Screen `id`, written as an edit writes it.
	function b.edit(id, f)
		local i = b.at(id)
		local r = table.clone(roots:peek()[i])
		r.nodes = table.clone(r.nodes)
		f(r.nodes, r)
		r.v = (r.v or 0) + 1
		roots:set_key(i, r)
	end
	function b.frame(live)
		frames[live] = (frames[live] or 0) + 1
		for i, r in roots:peek() do
			for _, it in r.nodes do
				for _, p in it.fill or {} do if p.live == live then roots.items:set_key({ i, "motion" }, frames[live]) end end
			end
		end
	end
	b.again()
	if not opts.still then b.pass() end
	return b
end
local function change(nodes, id, with)
	for i, it in nodes do
		if it.id == id then
			it = table.clone(it)
			for k, v in with do it[k] = if v == "none" then nil else v end
			nodes[i] = it
			return
		end
	end
	error("no " .. id)
end
-- The board against one drawn fresh from the same roots, the drag's state included.
local function fresh(b, what)
	local lives = {}
	for i, it in b.roots.items:peek() do lives[i] = it.live end
	local native = show(b.native)
	local f = board(b.roots:peek(), { view = b.view })
	for i, live in lives do if live then f.roots:set_live(i, live) end end
	local same = b.picture() == f.picture()
	ok(same, what .. ": the board shows what one drawn fresh shows")
	ok(native == show(f.native), what .. `: the streams know the same, {native} and {show(f.native)}`)
	return same
end

local function box(x, y, w, h) return { x = x, y = y, w = w, h = h } end
local function solid(c) return { k = "solid", color = c } end
local function paint(live, more)
	local p = { live = live, mode = "cover" }
	for k, v in more or {} do p[k] = v end
	return p
end
local SILK, AURORA, FOIL, STREAM = "shader/silk", "shader/aurora", "shader/chrome-pro", "shader/paper"
-- A Screen: a frame, a plain card, a layer with `live` (if any), and words over them.
local function screen(id, x, live, more)
	local r = { id = id, v = 1, nodes = {
		{ id = id .. ".frame", box = box(x, 0, 300, 400), clip = true, n = 3, fill = { solid("white") }, stroke = { w = 1 } },
		{ id = id .. ".card", p = id .. ".frame", box = box(x + 10, 10, 80, 60), fill = { solid("grey") } },
		{ id = id .. ".art", p = id .. ".frame", box = box(x + 100, 100, 160, 90), fill = { if live then paint(live, more) else solid("blue") } },
		{ id = id .. ".words", p = id .. ".frame", box = box(x + 10, 300, 200, 20), text = { s = "words" } },
	} }
	return r
end
-- Two Screens with an effect between plain ones; with `filler` a large document.
local function page(filler)
	local list = { screen("a", 0), screen("b", 400, SILK), screen("c", 800), screen("d", 1200, FOIL), screen("e", 1600) }
	if filler then
		local many = table.create(1700)
		for i = 1, 1700 do many[i] = { id = "f" .. i, box = box(2000 + i, 0, 1, 1), fill = { solid("red") } } end
		table.insert(list, { id = "f", v = 1, nodes = many })
	end
	return list
end

-- What is picked live on a layer, or written to it, with an effect inside it: painted in one part, the one its own is in,
-- and the canvases then show what they show once it is really set.
local function picked()
	local GREEN, GRADIENT = solid("picked"), { k = "linear", stops = { { 0, "picked" }, { 1, "black" } } }
	local function drawn(b)
		local out = {}
		for i, c in ipairs(b.canvases()) do out[i] = `{c.canvas.id}: ` .. table.concat(c.drawn, " ") end
		return table.concat(out, "\n")
	end
	local function times(text, what) return select(2, string.gsub(text, what, "")) end
	-- which layers of a part are noted as having their own fill or stroke in another one
	local noted, NOTE = {}, "return part, bare"
	function ui.noted(bare) for id in bare do table.insert(noted, id) end end
	local notes = string.find(gpu_src, NOTE, 1, true)
	if notes then G = stack_of(string.sub(gpu_src, 1, notes - 1) .. "ui.noted(bare) " .. string.sub(gpu_src, notes)) end
	for _, size in { "large", "small", "small, with a streamed fill" } do
		for _, kind in { SILK, FOIL, "shader/frost", "gif/one" } do
			draw.images["one"] = { gif = true }
			local l = page(size == "large")
			if string.find(size, "streamed", 1, true) then table.insert(l, 2, screen("s", 100, STREAM)) end
			-- b.frame holds a card, a panel with two cards and the effect between them, an icon and words
			local at = if l[2].id == "b" then 2 else 3
			local effect = paint(kind)
			effect.gif = kind == "gif/one" or nil
			l[at] = { id = "b", v = 1, nodes = {
				{ id = "b.frame", box = box(400, 0, 300, 400), clip = true, n = 7, fill = { solid("white") }, stroke = { w = 1 }, shape = { k = "rect", r = { 4, 4, 4, 4 } } },
				{ id = "b.card", p = "b.frame", box = box(410, 10, 80, 60), fill = { solid("grey") } },
				{ id = "b.panel", p = "b.frame", box = box(490, 80, 190, 200), clip = true, n = 3, fill = { solid("ivory"), solid("sand") }, stroke = { w = 2 }, shape = { k = "rect", r = { 8, 8, 8, 8 } } },
				{ id = "b.under", p = "b.panel", box = box(495, 90, 40, 40), fill = { solid("blue") } },
				{ id = "b.art", p = "b.panel", box = box(500, 100, 160, 90), fill = { effect } },
				{ id = "b.over", p = "b.panel", box = box(505, 110, 40, 40), fill = { solid("red") }, stroke = { w = 3 } },
				{ id = "b.icon", p = "b.frame", box = box(410, 340, 20, 20), icon = { name = "star", color = "black" } },
				{ id = "b.words", p = "b.frame", box = box(410, 300, 200, 20), text = { s = "words" }, fill = { solid("ink") } },
			} }
			table.clear(noted)
			local b = board(l)
			local m, before = b.mounts, drawn(b)
			-- (only copies that are drawn: the frames round the effect and the effect's own layer, none of the other five)
			local round, other = 0, 0
			for _, id in noted do
				if id == "b.frame" or id == "b.panel" or id == "b.art" then round += 1 elseif string.sub(id, 1, 2) == "b." then other += 1 end
			end
			ok(not notes or round > 0 and round <= 12 and other == 0, `{size}, {kind}: noted {round} copies of the frames round the effect, and {other} of layers that are in one part`)
			local name = `{size}, {kind}: `
			ok(#b.canvases() > 2, name .. "the board is in parts")
			for _, layer in { "b.frame", "b.panel", "b.card", "b.under", "b.over", "b.words", "b.icon" } do
				local it
				for _, n in b.roots:peek()[at].nodes do if n.id == layer then it = n end end
				local picks = { ["fill"] = { fill = { GREEN } }, ["gradient"] = { fill = { GRADIENT } } }
				if layer == "b.icon" then picks = { ["icon"] = { icon = { name = "star", color = "picked" } } } end
				if it.stroke then
					picks["outline"] = { stroke = { w = it.stroke.w, fill = { GREEN } } }
					picks["wider outline"] = { stroke = { w = 9, fill = { GREEN } } }
					picks["fill and outline"] = { fill = { GREEN }, stroke = { w = 1, fill = { solid("picked too") } } }
				elseif layer ~= "b.icon" then
					picks["first outline"] = { stroke = { w = 1, fill = { GREEN } } }
				end
				for what, look in picks do
					local this = `{name}{what} of {layer}`
					b.roots:set_live(b.at("b"), { paints = { [layer] = look }, v = b.roots:peek()[at].v })
					local live = drawn(b)
					-- (an effect that works on a picture still has the parts made anew when what lies under it is edited)
					ok(b.key() ~= "plain" and (b.mounts == m or kind == "shader/frost"), this .. ": stays in the parts")
					local want = if what == "fill and outline" then 2 else 1
					ok(times(live, "picked") == want, this .. `: painted in one part only, not {times(live, "picked") / want}`)
					b.roots:set_live(b.at("b"), false)
					ok(drawn(b) == before, this .. ": and gone again")
					local old = {}
					for k in look do old[k] = if it[k] == nil then "none" else it[k] end
					b.edit("b", function(nodes) change(nodes, layer, look) end)
					ok(drawn(b) == live, this .. ": what is picked shows as it does once it is set")
					b.edit("b", function(nodes) change(nodes, layer, old) end)
				end
			end
			-- (what a pick carries besides is for every copy: no part takes it away)
			for _, layer in { "b.frame", "b.panel" } do
				local there = 0
				for _, c in ipairs(b.canvases()) do if string.find(table.concat(c.drawn, " "), layer, 1, true) then there += 1 end end
				b.roots:set_live(b.at("b"), { paints = { [layer] = { fill = { GREEN }, more = "besides" } }, v = b.roots:peek()[at].v })
				ok(there > 1 and times(drawn(b), "besides") == there, `{name}a pick's other field on {layer}: on its copy in each of the {there} parts, not {times(drawn(b), "besides")}`)
				b.roots:set_live(b.at("b"), false)
			end
			-- what is written at once and has no live state of its own
			for _, layer in { "b.frame", "b.panel" } do
				b.edit("b", function(nodes) change(nodes, layer, { fx = { { k = "shadow", color = "picked" } } }) end)
				ok(times(drawn(b), "picked") == 1, `{name}a shadow of {layer}: in one part only`)
				b.edit("b", function(nodes) change(nodes, layer, { fx = "none" }) end)
				for _, more in { { op = 0.1234 }, { shape = { k = "rect", r = { 77.4321, 77.4321, 77.4321, 77.4321 } } } } do
					local mark = if more.op then "0.1234" else "77.4321"
					local there = 0
					for _, c in ipairs(b.canvases()) do if string.find(table.concat(c.drawn, " "), layer, 1, true) then there += 1 end end
					local old = {}
					for k in more do for _, n in b.roots:peek()[at].nodes do if n.id == layer then old[k] = n[k] or "none" end end end
					b.edit("b", function(nodes) change(nodes, layer, more) end)
					ok(there > 1 and times(drawn(b), mark) == there * (if more.op then 1 else 4), `{name}{next(more)} of {layer}: on its copy in each of the {there} parts that hold its layers`)
					b.edit("b", function(nodes) change(nodes, layer, old) end)
				end
			end
			fresh(b, name .. "all taken back")
		end
	end
	draw.images["one"], ui.noted, G = nil, nil, stack_of(gpu_src)
end

local function edits()
	for _, large in { false, true } do
		local size = if large then "large: " else "small: "
		do -- the plain edits a person makes
			local b = board(page(large))
			local m = b.mounts
			local square = { id = "@new", p = "c.frame", box = box(820, 200, 40, 40), fill = { solid("red") } }
			local function insert(nodes) table.insert(nodes, 4, square) change(nodes, "c.frame", { n = 4 }) end
			draws = 0
			b.edit("c", insert)
			ok(draws == 1, size .. `only the changed Screen is drawn, once: {draws}`)
			ok(b.mounts == m, size .. "a new square unmounts nothing")
			fresh(b, size .. "a new square")
			b.edit("c", function(nodes) change(nodes, "@new", { id = "n1" }) end)
			ok(b.mounts == m, size .. "its answer unmounts nothing")
			fresh(b, size .. "its answer")
			for _, id in { "b", "d" } do -- in a Screen with an effect, under it and over it
				b.edit(id, function(nodes) change(nodes, id .. ".card", { fill = { solid("green") } }) end)
				b.edit(id, function(nodes) change(nodes, id .. ".words", { text = { s = "other words" } }) end)
				b.edit(id, function(nodes)
					table.insert(nodes, 2, { id = "@new", p = id .. ".frame", box = box(420, 200, 40, 40), fill = { solid("red") } })
					change(nodes, id .. ".frame", { n = 4 })
				end)
				ok(b.mounts == m, size .. `edits beside the effect of {id} unmount nothing`)
				fresh(b, size .. "edits beside the effect of " .. id)
			end
			ok(b.blank == 0, size .. `no Screen lost its drawing: {b.blank}`)
		end
		do -- two edits before a frame, and an answer in the same one as a preview
			local b = board(page(large))
			local m = b.mounts
			b.batch(function()
				b.edit("a", function(nodes) change(nodes, "a.card", { fill = { solid("green") } }) end)
				b.edit("b", function(nodes) change(nodes, "b.card", { fill = { solid("green") } }) end)
				b.edit("a", function(nodes) change(nodes, "a.words", { text = { s = "two" } }) end)
			end)
			ok(b.mounts == m, size .. "two edits in one frame unmount nothing")
			fresh(b, size .. "two edits in one frame")
			b.batch(function()
				b.edit("b", function(nodes) change(nodes, "b.card", { box = box(405, 10, 80, 60) }) end) -- the preview
				b.edit("b", function(nodes) change(nodes, "b.card", { box = box(406, 10, 80, 60) }) end) -- the answer
			end)
			ok(b.mounts == m, size .. "a preview and its answer in one frame unmount nothing")
			fresh(b, size .. "a preview and its answer in one frame")
			b.batch(function() -- and where the second one changes the cutting
				b.edit("b", function(nodes) change(nodes, "b.card", { fill = { solid("black") } }) end)
				b.edit("a", function(nodes) change(nodes, "a.art", { fill = { paint(AURORA) } }) end)
			end)
			fresh(b, size .. "an edit and a new effect in one frame")
		end
		do -- Screens deleted, added, moved away and back
			local b = board(page(large))
			local m = b.mounts
			local all = b.roots:peek()
			local function without(list, id)
				local out = {}
				for _, r in list do if r.id ~= id then table.insert(out, r) end end
				return out
			end
			b.roots:set(without(all, "c"))
			ok(b.mounts == m, size .. "a deleted Screen without effects unmounts nothing")
			fresh(b, size .. "a deleted Screen")
			b.roots:set(all)
			ok(b.mounts == m, size .. "and nothing when it is back")
			fresh(b, size .. "the Screen back")
			b.roots:set(without(all, "b"))
			fresh(b, size .. "a deleted Screen with an effect")
			b.roots:set(all)
			fresh(b, size .. "that Screen back")
			b.roots:set({ screen("z", 0, SILK), screen("y", 500) }) -- another page
			fresh(b, size .. "another page")
			local changed = table.clone(all)
			changed[3] = screen("c", 900)
			b.roots:set(changed)
			fresh(b, size .. "the first page again, changed meanwhile")
			b.roots:set({})
			b.roots:set(all)
			fresh(b, size .. "an empty page and back")
		end
		do -- stacking order
			local b = board({ screen("a", 0), screen("c", 50), screen("b", 400, SILK), screen("e", 450) })
			if large then
				local l = table.clone(b.roots:peek())
				table.insert(l, page(true)[6])
				b = board(l)
			end
			local m = b.mounts
			local l = table.clone(b.roots:peek())
			l[1], l[2] = l[2], l[1]
			b.roots:set(l)
			ok(b.mounts == m, size .. "two Screens without effects change places, nothing is unmounted")
			fresh(b, size .. "two Screens change places")
			l = table.clone(l)
			l[2], l[3] = l[3], l[2]
			b.roots:set(l)
			ok(b.mounts > m, size .. "a Screen goes over one with an effect: another cutting")
			fresh(b, size .. "a Screen over one with an effect")
		end
		do -- a stream's frame, then an edit, then a frame
			local b = board((function() local l = page(large) table.insert(l, 2, screen("s", 100, STREAM)) return l end)())
			local m = b.mounts
			b.frame(STREAM)
			fresh(b, size .. "a streamed fill's frame")
			for _, id in { "a", "s", "b", "e" } do
				b.edit(id, function(nodes) change(nodes, id .. ".card", { fill = { solid("green") } }) end)
				ok(b.mounts == m, size .. `with a streamed fill on the board, an edit in {id} unmounts nothing`)
				fresh(b, size .. `with a streamed fill on the board, an edit in {id}`)
			end
			b.frame(STREAM)
			fresh(b, size .. "a frame after the edits")
			b.edit("e", function(nodes) change(nodes, "e.art", { fill = { paint(STREAM) } }) end)
			fresh(b, size .. "a streamed fill in another part")
			b.frame(STREAM)
			fresh(b, size .. "and its next frame")
			b.edit("e", function(nodes) change(nodes, "e.art", { fill = { solid("blue") } }) end)
			fresh(b, size .. "that fill gone")
		end
		do -- the same effect once more where it can't be one: it is streamed everywhere then
			local b = board(page(large))
			ok(b.native[SILK] == true, size .. "an effect of its own isn't streamed")
			b.edit("e", function(nodes) change(nodes, "e.art", { fill = { paint(SILK) }, xf = { r = 10 } }) end)
			ok(b.native[SILK] == nil, size .. "used in a turned layer too, it is")
			fresh(b, size .. "an effect in a turned layer")
			b.edit("e", function(nodes) change(nodes, "e.art", { fill = { solid("blue") }, xf = "none" }) end)
			ok(b.native[SILK] == true, size .. "and no more once that is gone")
			fresh(b, size .. "the turned layer plain again")
		end
	end

	do -- a document grows past the size its parts are drawn Screen by Screen from, with a streamed fill
		local l = page(false)
		table.insert(l, screen("s", 100, STREAM))
		local b = board(l)
		l = table.clone(b.roots:peek())
		table.insert(l, page(true)[6])
		b.roots:set(l)
		fresh(b, "a small document grown large")
		b.edit("a", function(nodes) change(nodes, "a.card", { fill = { solid("green") } }) end)
		fresh(b, "and an edit in it")
		table.remove(l)
		b.roots:set(table.clone(l))
		fresh(b, "and small again")
	end
	do -- after every kind of write in roots.luau the key has run: it alone can let a stack go whose cutting a draw found changed
		local b = board(page(true))
		local writes = {
			set = function() b.roots:set(table.clone(b.roots:peek())) end,
			set_key = function() b.edit("a", function(nodes) change(nodes, "a.card", { fill = { solid("green") } }) end) end,
			touch = function() b.roots:touch() end,
			["set, the cutting changed"] = function()
				local l = table.clone(b.roots:peek())
				table.insert(l, 1, screen("n", 2000, AURORA))
				b.roots:set(l)
			end,
			["set_key, the cutting changed"] = function() b.edit("c", function(nodes) change(nodes, "c.art", { fill = { paint(AURORA) } }) end) end,
			["set_key, the effect gone"] = function() b.edit("b", function(nodes) change(nodes, "b.art", { fill = { solid("blue") } }) end) end,
			set_live = function() b.roots:set_live(b.at("a"), { hide = { ["a.card"] = true } }) end,
		}
		for name in b.roots do
			if type(b.roots[name]) == "function" and not table.find({ "get", "peek", "live_at", "full" }, name) then
				ok(writes[name] ~= nil, "a write this test doesn't know: " .. name)
			end
		end
		for name, write in writes do
			local keys, rev = b.keys, b.roots.rev
			write()
			ok(b.keys > keys, name .. ": the key has run again")
			ok(string.find(name, "^set") == nil or name == "set_live" or b.roots.rev > rev, name .. ": rev went up")
			fresh(b, name)
			b.roots:set_live(b.at("a"), false)
		end
	end
	do -- the timeline opened and closed within a frame, an edit drawn between
		local b = board(page(true))
		local m = b.mounts
		local active = ui.state("design-lab.timeline.active", false)
		b.batch(function()
			active:set("d")
			b.edit("b", function(nodes) change(nodes, "b.card", { fill = { solid("green") } }) end)
			b.draw_now()
			active:set(false)
		end)
		ok(b.mounts == m, "the timeline opened and closed in a frame unmounts nothing")
		b.edit("e", function(nodes) change(nodes, "e.card", { fill = { solid("green") } }) end)
		fresh(b, "an edit while the timeline was open for less than a frame")
	end
	for what, shared in { ["the same roots"] = true, ["roots of its own"] = false } do -- the board open twice
		what = "two boards, each with " .. what .. ": "
		local a = board(page(true))
		local b = board(a.roots:peek(), { beside = if shared then a else nil, view = state({ x = -700, y = 0, zoom = 1 }) })
		local function both(id, f) -- one is edited; the other gets the edit at once, or as the service sends it on
			a.edit(id, f)
			if not shared then b.roots:set_key(b.at(id), a.roots:peek()[a.at(id)]) end
		end
		local function right(name) fresh(a, what .. name .. ", the one") fresh(b, what .. name .. ", the other") end
		local m, n = a.mounts, b.mounts
		both("b", function(nodes) change(nodes, "b.card", { fill = { solid("green") } }) end)
		ok(a.mounts == m and b.mounts == n, what .. "an edit unmounts nothing in either")
		right("an edit")
		both("c", function(nodes) change(nodes, "c.art", { fill = { paint("shader/color-field") } }) end)
		a.pass()
		ok(a.mounts == m + 1 and b.mounts == n + 1, what .. `a new effect: each makes its stack anew, once: {a.mounts - m}, {b.mounts - n}`)
		right("a new effect")
		both("c", function(nodes) change(nodes, "c.art", { fill = { solid("blue") } }) end)
		right("that effect gone")
		m, n = a.mounts, b.mounts
		a.roots:set_live(a.at("a"), { hide = { ["a.card"] = true } })
		ok(a.mounts == m and b.mounts == n, what .. "a drag in one unmounts nothing in either")
		right("a drag in one")
		both("e", function(nodes) change(nodes, "e.card", { fill = { solid("green") } }) end)
		ok(a.mounts == m and b.mounts == n, what .. "nor an edit beside it")
		right("an edit beside the drag")
		a.batch(function()
			both("a", function(nodes) change(nodes, "a.card", { box = box(30, 10, 80, 60) }) end)
			a.roots:set_live(a.at("a"), false)
		end)
		b.run()
		ok(a.mounts == m and b.mounts == n, what .. "nor its end")
		right("the end of the drag")
		a.roots:set_live(a.at("b"), { hide = { ["b.art"] = true } }) -- (the effect itself is dragged)
		right("an effect dragged in one")
		if not shared then ok(b.mounts == n, what .. "the one standing still keeps its stack") end
		a.batch(function()
			both("b", function(nodes) change(nodes, "b.art", { box = box(520, 100, 160, 90) }) end)
			a.roots:set_live(a.at("b"), false)
		end)
		b.run()
		right("the effect dropped")
		masks_held = {}
		both("e", function(nodes) change(nodes, "e.art", { fill = { paint("glyph/shader/chrome-pro\nTwice\n{}") } }) end)
		a.pass() b.pass()
		local held = masks_held
		masks_held = nil
		ok(#held == 2, what .. `each asks for its mask: {#held}`)
		n = b.mounts
		held[1]()
		fresh(a, what .. "a mask come to one")
		ok(b.mounts == n, what .. "which leaves the other alone")
		held[2]()
		right("and to the other")
	end
	do -- how often the plan is made
		local b = board(page(true))
		plans = 0
		b.edit("c", function(nodes) change(nodes, "c.card", { fill = { solid("green") } }) end)
		ok(plans == 1, `one plan an edit, however many parts and Screens: {plans}`)
		plans = 0
		b.batch(function()
			for n = 1, 5 do b.edit("c", function(nodes) change(nodes, "c.card", { fill = { solid("shade " .. n) } }) end) end
		end)
		ok(plans == 1, `one for five edits in a frame: {plans}`)
		plans = 0
		for n = 1, 60 do b.roots:set_live(b.at("c"), { paints = { ["c.card"] = { fill = { solid("shade " .. n) } } } }) end
		ok(plans == 0, `none for a slider's or a drag's 60 moves: {plans}`)
		b.frame(FOIL)
		ok(plans == 0, `none for a stream's frame: {plans}`)
	end
	for _, size in { "large", "small", "small, with a streamed fill" } do -- what a drag shows beside an effect stays in the parts
		local l = page(size == "large")
		if string.find(size, "streamed", 1, true) then table.insert(l, 2, screen("s", 100, STREAM)) end
		local b = board(l)
		local m = b.mounts
		local function drag(id, live, stays, what)
			what = size .. ": " .. what
			local was = b.picture()
			b.roots:set_live(b.at(id), live)
			ok(b.picture() ~= was, what .. " is seen")
			ok((b.key() ~= "plain") == stays, what .. (if stays then " stays in the parts" else " goes to one drawing"))
			fresh(b, what)
			b.frame(STREAM)
			fresh(b, what .. ", after a stream's frame")
			b.roots:set_live(b.at(id), false)
			ok(b.key() ~= "plain", what .. ": in parts at its end")
			fresh(b, what .. ", its end")
		end
		local map = { a = 1, b = 0, c = 0, d = 1, e = 5, f = 0 }
		for id, first in { b = "b", d = "d", c = "c" } do
			drag(id, { hide = { [first .. ".card"] = true }, v = 1 }, true, "a layer of " .. id .. " lifted out")
			drag(id, { maps = { [first .. ".words"] = map } }, true, "a layer of " .. id .. " moved")
			drag(id, { boxes = { [first .. ".card"] = { w = 5, h = 5 } } }, true, "a layer of " .. id .. " resized")
			drag(id, { paints = { [first .. ".card"] = { fill = { solid("green") } } } }, true, "a layer of " .. id .. " recoloured")
			drag(id, { paints = { [first .. ".frame"] = { fill = { solid("green") } } } }, true, "the frame of " .. id .. " recoloured")
			drag(id, { texts = { [first .. ".words"] = "typed" } }, true, "words of " .. id .. " typed")
		end
		-- what lies under an effect that reads it: the parts under it follow the drag, and it reads them as they are
		b.edit("b", function(nodes) change(nodes, "b.art", { fill = { paint("shader/frost") } }) end)
		b.pass()
		m = b.mounts
		drag("b", { hide = { ["b.card"] = true }, v = 2 }, true, "a layer under a frost lifted out")
		drag("b", { paints = { ["b.card"] = { fill = { solid("green") } } } }, true, "a layer under a frost recoloured")
		drag("b", { paints = { ["b.frame"] = { fill = { solid("green") } } } }, true, "the frame under a frost recoloured")
		ok(b.mounts == m, size .. `: none of those unmounts anything: {b.mounts - m}`)
		for _, layer in { "b.art", "b.frame" } do
			for _, kind in { "hide", "maps", "boxes", "shapes" } do
				drag("b", { [kind] = { [layer] = true } }, false, `{kind} of {layer}, an effect in it,`)
			end
		end
		drag("b", { paints = { ["b.art"] = { fill = { solid("green") } } } }, false, "the effect's own fill previewed")
		drag("b", { texts = { ["b.art"] = "typed" } }, false, "the effect's own words typed")
		drag("b", { after = 3 }, false, "something this doesn't know")
		-- a mask beside the effect: it cuts every layer after it up to the next mask, and those inside them
		b.edit("b", function(nodes)
			change(nodes, "b.art", { fill = { paint(SILK) }, mk = "b.mask" })
			table.insert(nodes, 3, { id = "b.mask", p = "b.frame", mask = true, shape = { k = "ellipse" }, box = box(480, 80, 60, 60), fill = { solid("black") } })
			table.insert(nodes, 5, { id = "b.next", p = "b.frame", mask = true, shape = { k = "ellipse" }, box = box(410, 290, 60, 60), fill = { solid("black") } })
			change(nodes, "b.words", { mk = "b.next" })
			change(nodes, "b.frame", { n = 5 })
		end)
		b.pass()
		for _, kind in { "hide", "maps", "boxes", "shapes" } do
			drag("b", { [kind] = { ["b.mask"] = true } }, false, kind .. " of a mask over the effect")
		end
		drag("b", { hide = { ["b.next"] = true } }, true, "a mask over other layers lifted out")
		b.edit("b", function(nodes)
			table.insert(nodes, 4, { id = "b.group", p = "b.frame", mk = "b.mask", n = 1, box = box(480, 80, 200, 200) })
			change(nodes, "b.art", { p = "b.group", mk = "none" })
			change(nodes, "b.frame", { n = 6 })
		end)
		b.pass()
		drag("b", { hide = { ["b.mask"] = true } }, false, "a mask over the group the effect is in")
		for n = 1, 2 do -- and the edit at a drag's end, beside an effect
			m = b.mounts
			b.roots:set_live(b.at("b"), { hide = { ["b.card"] = true } })
			b.batch(function()
				b.edit("b", function(nodes) change(nodes, "b.card", { box = box(410 + n, 10, 80, 60) }) end)
				b.roots:set_live(b.at("b"), false)
			end)
			ok(b.mounts == m, size .. ": a drag beside an effect and its drop unmount nothing")
			fresh(b, size .. ": a drag beside an effect and its drop")
		end
		b.roots:set_live(b.at("b"), { hide = { ["b.card"] = true } })
		b.edit("e", function(nodes) change(nodes, "e.card", { fill = { solid("green") } }) end)
		ok(b.mounts == m, size .. ": an edit elsewhere during a drag unmounts nothing")
		b.edit("e", function(nodes) change(nodes, "e.art", { fill = { paint(AURORA) } }) end)
		ok(b.key() ~= "plain", size .. ": a new effect elsewhere during a drag doesn't go to one drawing")
		fresh(b, size .. ": a new effect elsewhere during a drag")
	end
	do -- a drag in a Screen without effects keeps the stack, after edits too (large documents)
		local b = board(page(true))
		for n = 1, 3 do
			b.edit("a", function(nodes) change(nodes, "a.card", { fill = { solid("shade " .. n) } }) end)
			local m = b.mounts
			b.roots:set_live(b.at("a"), { hide = { ["a.card"] = true } })
			ok(b.mounts == m, "a drag after an edit unmounts nothing")
			fresh(b, "a drag after an edit")
			b.batch(function()
				b.edit("a", function(nodes) change(nodes, "a.card", { box = box(10 + n, 10, 80, 60) }) end)
				b.roots:set_live(b.at("a"), false)
			end)
			ok(b.mounts == m, "and its end unmounts nothing")
			fresh(b, "the end of a drag")
		end
	end
	do -- a mask that comes late, beside an edit
		masks_held = {}
		local b = board(page(true))
		local m = b.mounts
		b.edit("a", function(nodes) change(nodes, "a.card", { fill = { solid("green") } }) end)
		ok(b.mounts == m, "an edit while a mask is on its way unmounts nothing")
		local held = masks_held
		masks_held = nil
		ok(#held == 1, `asked for once: {#held}`)
		for _, give in held do give() end
		ok(b.mounts == m + 1, `the mask mounts the parts again, once: {b.mounts - m}`)
		fresh(b, "a mask that came late")
	end
	for _, opening in { false, true } do -- the stack made anew before its timers have run: what they were for still happens
		local what = if opening then "pages just in: " else "a board just opened: "
		local b = board(page(true), { still = true, opening = opening })
		if opening then
			b.roots.opening = false
			b.roots:touch()
		end
		local m = b.mounts
		b.edit("c", function(nodes) change(nodes, "c.art", { fill = { paint("shader/ripple") } }) end)
		ok(b.mounts == m + 1, what .. "a new effect in the first frame makes the stack anew")
		b.pass()
		ok(b.native[FOIL] == true, what .. "the foil's mask was asked for all the same")
		if opening then ok(b.covered() == false, what .. "the first drawing, kept behind for a moment, is gone") end
	end
	do -- a picture an effect works on (frost): asked again for the changed Screen
		local b = board({ screen("a", 0), screen("b", 400, "shader/frost") })
		b.edit("b", function(nodes) change(nodes, "b.card", { fill = { solid("green") } }) end)
		b.pass()
		fresh(b, "an edit under an effect that works on a picture")
		local m = b.mounts
		b.edit("a", function(nodes) change(nodes, "a.card", { fill = { solid("green") } }) end)
		ok(b.mounts == m, "an edit in another Screen asks for no picture again")
	end
	for what, live in { shader = "shader/silk-alternate", mask = "glyph/shader/chrome-pro\nNever seen\n{}", picture = "shader/frost" } do
		-- an effect that needs something new: the edit's own draw only finds that out, the next stack starts it
		G = stack_of(gpu_src)
		local b = board(page(true))
		b.edit("c", function(nodes) change(nodes, "c.art", { fill = { paint(live) } }) end)
		b.pass()
		ok(b.native[live] == true, `an effect with a new {what} is one of its own`)
		fresh(b, "an effect with a new " .. what)
	end
	if string.find(gpu_src, "Motion.all_native", 1, true) then -- fills drawn inside the canvas, then one that isn't beside them
		natives[SILK], natives[FOIL] = true, true
		local b = board(page(true))
		local m = b.mounts
		ok(b.key() == "plain", "a board of such fills is one drawing")
		b.edit("b", function(nodes) change(nodes, "b.card", { fill = { solid("green") } }) end)
		ok(b.mounts == m, "an edit in it unmounts nothing")
		fresh(b, "an edit in one drawing")
		draw.images.pic = { w = 1, h = 1 }
		b.edit("c", function(nodes) change(nodes, "c.art", { fill = { paint("gif/pic") } }) end)
		fresh(b, "a GIF beside such fills")
		m = b.mounts
		b.edit("b", function(nodes) change(nodes, "b.card", { fill = { solid("black") } }) end)
		ok(b.mounts == m, "an edit beside the GIF unmounts nothing")
		fresh(b, "an edit beside the GIF")
		b.edit("c", function(nodes) change(nodes, "c.art", { fill = { solid("blue") } }) end)
		ok(b.key() == "plain", "one drawing again once the GIF is gone")
		fresh(b, "the GIF gone")
		draw.images.pic = nil
		table.clear(natives)
	end
	do -- play and speed
		local b = board(page(true))
		b.edit("b", function(nodes) change(nodes, "b.card", { fill = { solid("green") } }) end)
		motion.st:set(false)
		ok(b.picture():find("0.0000", 1, true) ~= nil, "paused")
		motion.st:set(true)
		fresh(b, "paused and played again")
	end

end

-- What an effect is made from: each changed alone, the effect must follow. The last Screen shows the new fill from
-- the start, so nothing has to be compiled or asked for: only the comparison can see the change.
local function fields()
	local function follows(what, first, second, opts)
		opts = opts or {}
		one_bitmap, one_program = if opts.bitmap then { w = 10, h = 10 } else nil, opts.program or false
		G = stack_of(opts.src or gpu_src)
		local known = screen("z", 3000)
		known.nodes[3].fill = second.nodes[3].fill or second.nodes[4].fill
		local b = board({ screen("a", 0), first, screen("c", 800), known })
		b.roots:set_key(2, second)
		b.pass()
		fresh(b, "an effect's " .. what)
		one_bitmap, one_program = nil, false
	end
	local function with(live, id, change_to, more)
		local r = screen("b", 400, live, more)
		for k, v in change_to or {} do
			for _, it in r.nodes do if it.id == id then it[k] = v end end
		end
		return r
	end
	local art, frame = "b.art", "b.frame"
	for k, v in { x = 510, y = 110, w = 150, h = 80 } do
		local moved = box(500, 100, 160, 90)
		moved[k] = v
		follows("box " .. k, with(SILK), with(SILK, art, { box = moved }))
	end
	-- (the clip alone: the layer reaches over its frame's edge, and the frame's edge moves)
	local over = box(390, -10, 500, 500)
	for k, v in { x = 405, y = 5, w = 290, h = 390 } do
		local edge = box(400, 0, 300, 400)
		edge[k] = v
		local one, two = with(SILK, art, { box = over }), with(SILK, art, { box = over })
		two.nodes[1].box = edge
		follows("clip " .. k, one, two)
	end
	local under = box(380, -20, 520, 520)
	for k, v in { x = 385, y = -15, w = 500, h = 510 } do
		local moved = table.clone(under)
		moved[k] = v
		follows("box " .. k .. " under the same clip", with(SILK, art, { box = under }), with(SILK, art, { box = moved }))
	end
	follows("opacity", with(SILK), with(SILK, art, { op = 0.5 }))
	follows("opacity from its frame", with(SILK), with(SILK, frame, { op = 0.5 }))
	follows("opacity from its fill", with(SILK), with(SILK, nil, nil, { op = 0.5 }))
	follows("corners", with(SILK), with(SILK, art, { shape = { k = "rect", r = { 8, 8, 8, 8 } } }))
	follows("shape", with(SILK, art, { shape = { k = "rect", r = { 8, 8, 8, 8 } } }), with(SILK, art, { shape = { k = "ellipse" } }))
	local tall = box(500, 100, 160, 150)
	follows("fit", with(SILK, art, { box = tall }), with(SILK, art, { box = tall }, { mode = "fill" }))
	follows("shader", with(SILK), with(AURORA))
	follows("colours", with('shader/color-field\n\n{"u_colorA":"#ef0188"}'), with('shader/color-field\n\n{"u_colorA":"#00ff88"}'))
	follows("kind, all else the same", with(SILK), with("shader/crt"), { program = true })
	follows("words", with("glyph/shader/chrome-pro\nOne\n{}"), with("glyph/shader/chrome-pro\nTwo\n{}"))
	follows("cut-out of words or of a shape, all else the same", with("glyph/shader/chrome-pro\nOne\n{}"), with("shader/chrome-pro\nOne\n{}"), { bitmap = true })
	follows("outline, all else the same", with("glyph/shader/chrome-pro\nOne\n{}"), with("glyph/shader/chrome-pro\nLegacy\n{}"), { bitmap = true })
	follows("place under the other layers", with(SILK), (function()
		local r = with(SILK)
		r.nodes[3], r.nodes[4] = r.nodes[4], r.nodes[3]
		return r
	end)())
	G = stack_of(gpu_src)

	-- The timeline open: a track's group is made from its layer's place, its clip and its rounded masks.
	local active = named["design-lab.timeline.active"] or ui.state("design-lab.timeline.active", false)
	local track = { x = { { t = 0, v = 0, ease = "linear" }, { t = 1000, v = 30 } }, opacity = { { t = 0, v = 0.6 } } }
	timeline.session.doc = timeline.normalize({ duration = 1000, tracks = { ["b.card"] = track, ["b.art"] = { opacity = { { t = 0, v = 0.3 } } } } })
	active:set("d")
	local function tracked(what, first, second)
		local b = board({ screen("a", 0), first, screen("c", 800) })
		b.roots:set_key(2, second)
		b.pass()
		fresh(b, "a track's " .. what)
	end
	local function round(r, fw)
		local s = with(nil, frame, { shape = { k = "rect", r = { r, r, r, r } } })
		s.nodes[1].box = box(400, 0, fw or 300, 400)
		return s
	end
	tracked("box", with(), with(nil, "b.card", { box = box(415, 10, 80, 60) }))
	tracked("clip", with(), (function() local r = with() r.nodes[1].box = box(400, 0, 250, 400) return r end)())
	tracked("rounded mask", round(8), round(12))
	tracked("layer", with(nil, "b.art", { box = box(410, 10, 80, 60) }), (function()
		local r = with(nil, "b.art", { box = box(410, 10, 80, 60) })
		r.nodes[2], r.nodes[3] = r.nodes[3], r.nodes[2]
		return r
	end)())
	do -- an edit beside the tracks, then another Screen in the same place in view
		local b = board({ screen("a", 0), screen("b", 400), screen("c", 5000) })
		local m = b.mounts
		b.edit("a", function(nodes) change(nodes, "a.card", { fill = { solid("green") } }) end)
		ok(b.mounts == m, "an edit beside a playing track unmounts nothing")
		fresh(b, "an edit beside a playing track")
		local l = b.roots:peek()
		b.roots:set({ l[1], screen("c", 400), screen("b", 5000) })
		fresh(b, "with the timeline open, another Screen comes into view where one goes out")
		timeline.session.doc = timeline.normalize({ duration = 1000, tracks = { ["c.card"] = track } })
		b = board({ screen("a", 0), screen("b", 400), screen("c", 5000) })
		b.roots:set({ screen("a", 0), screen("c", 400), screen("b", 5000) })
		fresh(b, "and one with a track where one without goes out")
	end
	active:set(false)
	timeline.session.doc = nil
	for s in hooks do hooks[s] = nil end
end
edits()
picked()
fields()

do -- a stack that stays keeps nothing of the Screens it showed before
	local b = board(page(true))
	local old = setmetatable({}, { __mode = "k" })
	local m = b.mounts
	for n = 1, 300 do
		local id = ({ "a", "b", "c", "d", "e" })[n % 5 + 1]
		old[b.roots:peek()[b.at(id)]] = true
		b.edit(id, function(nodes) change(nodes, id .. ".card", { fill = { solid("shade " .. n) } }) end)
	end
	collectgarbage("collect")
	collectgarbage("collect")
	local left = 0
	for _ in old do left += 1 end
	ok(b.mounts == m, "300 edits unmount nothing")
	ok(left <= 5, `of the 300 Screens written over, {left} are still held`)
	fresh(b, "300 edits")
end

-- Each thing an effect or a track is made from, left out of the comparison: the checks above must see it.
do
	local LINE = "	for k, v in a do\n		if not alike(v, b[k]) then\n"
	local from = string.find(gpu_src, LINE, 1, true)
	ok(from ~= nil, "the comparison is where this looks for it")
	local source, real_ok, real_failed = gpu_src, checks, failed
	quiet = true
	local missed = {}
	for _, name in if from then { "box", "clip", "x", "y", "w", "h", "op", "mode", "radius", "program", "name", "image", "glyph", "contour", "start", "masks" } else {} do
		gpu_src = string.sub(source, 1, from - 1) .. `	for k, v in a do\n		if k ~= "{name}" and not alike(v, b[k]) then\n` .. string.sub(source, from + #LINE)
		gpu_src = string.gsub(gpu_src, "		if a%[k%] == nil then", `		if k ~= "{name}" and a[k] == nil then`)
		G = stack_of(gpu_src)
		failed = 0
		local good = pcall(fields)
		if failed == 0 and good then table.insert(missed, name) end
	end
	quiet, gpu_src, checks, failed = false, source, real_ok, real_failed
	ok(#missed == 0, "left out of the comparison and not noticed: " .. table.concat(missed, ", "))
end

print(`{checks - failed} passed, {failed} failed`)
if failed > 0 then error("stack_test failed", 0) end
