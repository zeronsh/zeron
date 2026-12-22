-- A stack of retained board segments and GPU-painted rectangles. Compile
-- only bundled modules, with numerical literal values from the live key.
local ui = require("./pointer").ui
local Motion = require("./motion")
local Timeline = require("./timeline")
local Draw = require("./draw")
local available = require("./gpu_index")
local Speed = require("./speed")
local G = {}
local programs, failed = {}, {}
local count = 0

local function literal(spec, value)
	local typ = spec[1]
	if value == nil then
		value = spec[2]
	end
	local function number(x)
		local n = tonumber(x)
		assert(n and math.abs(n) <= 1e9, "bad shader value")
		return string.format("%.9f", n)
	end
	if typ == "float" then
		return number(value)
	end
	if typ == "int" then
		return tostring(math.floor(tonumber(number(value))))
	end
	local nums = {}
	if type(value) == "string" and value:sub(1, 1) == "#" then
		for pair in value:sub(2):gmatch("%x%x") do
			table.insert(nums, tonumber(pair, 16) / 255)
		end
	elseif type(value) == "string" then
		for part in value:gmatch("[^,]+") do
			table.insert(nums, part)
		end
	elseif type(value) == "table" then
		nums = value
	end
	local args = {}
	for i = 1, tonumber(typ:sub(-1)) do
		args[i] = number(nums[i] or (if i == 4 then 1 else 0))
	end
	return typ .. "f(" .. table.concat(args, ",") .. ")"
end

-- With `look` nothing is compiled: the second result says there is something to compile.
local function compile(key, name, preset, values, look)
	if programs[key] then
		return programs[key]
	end
	if failed[key] or count >= 128 then
		return
	end
	if look then
		return nil, true
	end
	local spec = require("./gpu_src/" .. name)
	local ok, shader = pcall(function()
		local uniforms = if values then Timeline.decode(values) else {}
		local base = spec.presets[preset or spec.default] or {}
		for k in uniforms do
			assert(spec.fields[k], "unknown uniform")
		end
		local code = spec.source:gsub("LAB_(u_[%w_]+)", function(k)
			return literal(spec.fields[k], uniforms[k] or base[k])
		end)
		if available[name] ~= "Procedural" then
			return ui.layer_shader(code)
		end
		return ui.shader(code)
	end)
	if ok then
		count += 1
		programs[key] = shader
		return shader
	end
	failed[key] = true
	print("design-lab GPU fallback", name, tostring(shader):sub(1, 200))
end

-- References belong to a scene revision, not to the shared shader program.
-- A camera move never re-records the canvas. Keep the key weak so edits
-- don't retain old scenes and their images.
local function reference(cache, ready, root, at, layer, kind, look)
	local entries = cache.refs[root.nodes]
	if look and (not entries or entries[at] == nil) then
		return nil, true
	end
	if not entries then
		entries = {}
		cache.refs[root.nodes] = entries
	end
	if entries[at] == nil then
		entries[at] = false
		local function complete(bitmap)
			if not cache.alive then return end
			entries[at] = bitmap or "failed"
			ready:set(ready:peek() + 1)
		end
		local src = { root = root, at = at, layer = layer, reference = kind }
		require("./backdrop")(ui, src, function(png)
			if not cache.alive then return end
			if not png then return complete(nil) end
			ui.decode_image(png):after(complete, function() complete(nil) end)
		end)
	end
	return entries[at]
end

-- A shape's mask comes from the renderer, which may be starting, busy or gone: asked for until it comes
-- or the board goes, each pause longer than the last. Only a mask that has come moves `ready` (the
-- parts mount again for it), and only one the last plan used. One no
-- layer uses any more (`cache.uses`, against the plan's `cache.round`) is let go at its next turn.
-- The first time is left in `cache.due` for a timer of the stack's (G.board): a stack that goes before its
-- timer has run takes the timer along, and the next one starts those still due.
local MASK_PAUSES = { 1000, 2000, 5000, 15000, 30000, 60000 } -- ms; the last one from then on
local function ask_mask(cache, ready, k, text, glyph)
	local tries = 0
	local function ask()
		if not cache.alive then
			return
		end
		if tries > 0 and cache.uses[k] ~= cache.round then
			cache[k], cache.uses[k] = nil, nil
			cache.n -= 1
			return
		end
		Motion.mask(text, glyph, function(b, encoded, why)
			if not cache.alive then
				return
			end
			if b then
				cache[k] = { bitmap = b, contour = encoded }
				if cache.uses[k] == cache.round then
					ready:set(ready:peek() + 1)
				end
				return
			end
			tries += 1
			if tries == 1 then
				print("design-lab: a shape's mask could not be made, asking again", tostring(why):sub(1, 200))
			end
			ui.after(MASK_PAUSES[math.min(tries, #MASK_PAUSES)], ask)
		end)
	end
	cache.due[k] = ask
end

-- `look`: only what is there already, nothing compiled or asked for (see `plan`).
local function descriptor(id, cache, ready, root, at, layer, look)
	if id:sub(1, 4) == "gif/" then
		local key = id:sub(5)
		if not Draw.images[key] then
			cache[id] = true
			return
		end
		return { image = Draw.images[key], name = "gif" }
	end
	local raw = id:gsub("^filter/[^/]+/", "")
	local glyph = raw:sub(1, 6) == "glyph/"
	raw = raw:gsub("^glyph/", "")
	local base, text, values = raw:match("^([^\n]+)\n([^\n]*)\n(.+)$")
	base = base or raw
	local name, preset = base:match("^preset/(.+)%-(%d+)$")
	name = name or base:match("^shader/(.+)$")
	if not available[name] or (glyph and available[name] ~= "Shape") then
		return
	end
	local program, asks = compile(base .. "\n" .. (values or ""), name, tonumber(preset), values, look)
	if not program then
		return nil, asks
	end
	local bitmap, contour
	if available[name] == "Image" then
		local kind = require("./gpu_src/" .. name).reference
		if kind then
			bitmap, asks = reference(cache, ready, root, at, layer, kind, look)
			if not bitmap or bitmap == "failed" then
				return nil, asks
			end
		end
	elseif available[name] == "Shape" then
		local k = (if glyph then "g:" else "m:") .. (text or "")
		cache.uses[k] = cache.round
		if cache[k] == nil then
			if cache.n >= 16 then
				return
			end
			if look then
				return nil, true
			end
			cache.n += 1
			cache[k] = false
			ask_mask(cache, ready, k, text, glyph)
		end
		local mask = cache[k]
		if not mask then
			return
		end
		bitmap, contour = mask.bitmap, mask.contour
	end
	return { program = program, name = name, image = bitmap, glyph = glyph, contour = contour }
end

-- The local camera is the same affine view used by ui.canvas. Crop
-- oversized 16:9 paints to their leaf box and then to all clipping parents.
local function element(e, view, speed, elapsed)
	local b, c = e.box, e.clip
	local function pos(axis, value)
		return function()
			local v = view:get()
			return if v then v[axis] + value * v.zoom else 0
		end
	end
	local function size(value)
		return function()
			local v = view:get()
			return if v then value * v.zoom else 0
		end
	end
	local a = {
		absolute = true,
		left = size(b.x - c.x),
		top = size(b.y - c.y),
		w = size(b.w),
		h = size(b.h),
		pointer_events = "none",
	}
	local crop = { 0, 0, 1, 1 }
	if e.mode == "cover" and not e.glyph and available[e.name] ~= "Image" then
		local k = (b.w / b.h) / (16 / 9)
		if k > 1 then
			crop = { 0, (1 - 1 / k) / 2, 1, 1 / k }
		else
			crop = { (1 - k) / 2, 0, k, 1 }
		end
	end
	local params = { { speed, elapsed, e.op, 0 }, crop, { b.w, b.h, 0, 0 } }
	if available[e.name] == "Shape" then
		-- A cropped glyph bitmap has different dimensions from a full mask.
		params[4] = { e.image.w, e.image.h, if e.contour then 1 else 0, 0 }
	end
	if e.name == "gif" then
		a.src = e.image
		a.fit = "cover"
		a.opacity = e.op
	elseif available[e.name] ~= "Procedural" then
		a.layer_shader = e.program
		a.layer_params = params
		a.layer_clock = speed > 0
		if e.image then
			a.src = e.image
			a.fit = if e.glyph or available[e.name] == "Image" then "fill" else "cover"
		else
			a.bg = "#00000001"
		end
	else
		a.bg_shader = e.program
		a.shader_params = params
		a.shader_clock = speed > 0
	end
	if e.radius > 0 then
		a.rounded = size(e.radius)
	end
	return ui.div({
		absolute = true,
		left = pos("x", c.x),
		top = pos("y", c.y),
		w = size(c.w),
		h = size(c.h),
		overflow = "hidden",
		pointer_events = "none",
		if a.src then ui.image(a) else ui.div(a),
	})
end

local function intersection(b, c)
	if not c then
		return b
	end
	local x, y = math.max(b.x, c.x), math.max(b.y, c.y)
	return { x = x, y = y, w = math.min(b.x + b.w, c.x + c.w) - x, h = math.min(b.y + b.h, c.y + c.h) - y }
end

-- Each boundary splits the retained display list. A track gets a group
-- containing its artwork AND its shader planes, in their original order.
-- The compositor needs tracks on screens intersecting the viewport.
-- Membership changes only at a screen boundary, never per animation tick.
-- Keep overflowing and transformed screens eligible conservatively.
local function visible_screens(list, spec)
	if type(spec.w) ~= "function" or type(spec.h) ~= "function" then return nil, "" end
	local v, w, h = spec.view:get(), spec.w(), spec.h()
	if not v or w <= 0 or h <= 0 then return nil, "" end
	local selected, ids = {}, {}
	for _, root in list do
		local it = root.nodes and root.nodes[1]
		local b = it and it.box
		if not b or it.xf or not it.clip or
			(b.x*v.zoom+v.x < w+32 and (b.x+b.w)*v.zoom+v.x > -32
			and b.y*v.zoom+v.y < h+32 and (b.y+b.h)*v.zoom+v.y > -32) then
			selected[root.id] = true
			table.insert(ids, root.id)
		end
	end
	return selected, table.concat(ids, ",")
end

-- What the board is cut into. `look`: for a board already mounted, from inside a draw too: it only
-- reads, and its last result says that something has to be compiled or asked for, which the next stack does.
-- An entry of `effects` holds everything its element is made from: `alike` compares the whole entry.
local function plan(list, cache, ready, speed, tracks, visible, look)
	local effects, ranges, active, skipped = {}, {}, {}, {}
	local asks = false
	local paints, groups = 0, 0
	local streamed, moving = {}, {}
	for _, root in list do
		local parents = {}
		local group, group_last
		local range = { root = root, first = #effects, slots = {}, before = {}, after = {}, moving = {} }
		ranges[root.id] = range
		for i, it in root.nodes or {} do
			local up = parents[it.p]
			local op = (if up then up.op else root.op0 or 1) * (it.op or 1)
			local clip = up and up.clip
			local hidden = it.hidden or (up and up.hidden)
			local b = it.box
			if tracks and tracks[it.id] and not hidden and (not visible or visible[root.id] or i == 1) then
				-- A nested pose or transformed ancestor needs the precise
				-- affine stack in the editor's original drawing path.
				if group or groups >= 24 or (up and up.complex) then
					return
				end
				-- A pre-rotated node is already drawn through its local
				-- transform. Use that same centre for the additional pose.
				local pivot = b
				if it.xf then
					local cx, cy = Draw.apply(Draw.local_map(it), b.w/2, b.h/2)
					pivot = { x = cx, y = cy, w = 0, h = 0 }
				end
				group = { first = #effects + 1, start = it.id, box = pivot, clip = clip,
					masks = up and up.masks }
				group_last = i + (it.n or 0)
				groups += 1
				table.insert(effects, group)
				clip = nil
			end
			range.moving[i] = group
			range.before[i] = #effects
			if (it.n or 0) > 0 then
				local shape = it.shape
				local region = if it.clip then intersection(b, clip) else clip
				local masks = up and up.masks
				local complex = it.xf or (up and up.complex)
				if it.clip and shape then
					-- Preserve every rounded mask independently. A rectangular
					-- child may trim just the bottom corners of its parent.
					local r = shape.r
					if shape.k == "ellipse" then
						complex = true
					elseif r then
						for _, corner in r do
							if corner ~= r[1] then complex = true end
						end
						if (r[1] or 0) > 0 then
							masks = { box = b, radius = r[1], outer = masks }
						end
					end
				end
				parents[it.id] = {
					op = op,
					hidden = hidden,
					complex = complex, masks = masks,
					clip = region,
				}
			end
			for j, p in it.fill or {} do
				if not p.live then
					continue
				end
				local area = intersection(b, clip)
				local e, new
				if
					not hidden
					and not it.xf
					and area.w > 0
					and area.h > 0
					-- Cheap procedural backgrounds share compiled programs. Leave
					-- them on the GPU even on boards with repeated effects.
					and paints < 24
					and j == #it.fill
					and (not p.gif or speed == 1)
				then
					if paints < 8 or available[p.live:match('^shader/([%w_%-]+)')] == 'Procedural' then
						e, new = descriptor(p.live, cache, ready, root, i, j, look)
						asks = asks or new == true
					end
				end
				if not e then
					skipped[p.live] = true
					streamed[#effects] = true
					if group then
						moving[p.live] = true
					end
					continue
				end
				active[p.live] = true
				e.box, e.clip, e.op, e.mode = b, area, op * (p.op or 1), p.mode
				local shape = it.shape
				e.radius = if shape and shape.k == "ellipse"
					then math.min(b.w, b.h) / 2
					elseif shape and shape.r then shape.r[1] or 0
					else 0
				paints += 1
				table.insert(effects, e)
				range.slots[i] = #effects
			end
			range.after[i] = #effects
			if group and group_last == i then
				range.groupPass = range.groupPass or {}
				for at = group.first, #effects do
					range.groupPass[at] = true
				end
				table.insert(effects, { stop = true })
				group = nil
			end
		end
		range.last = #effects
	end
	for id in skipped do
		active[id] = nil
	end
	return effects, ranges, active, streamed, moving, asks
end

-- The same value, or a table with the same in it. Nothing is listed by name, so nothing can be forgotten.
local function alike(a, b)
	if a == b then
		return true
	end
	if type(a) ~= "table" or type(b) ~= "table" then
		return false
	end
	for k, v in a do
		if not alike(v, b[k]) then
			return false
		end
	end
	for k in b do
		if a[k] == nil then
			return false
		end
	end
	return true
end

-- Whether a stack made from one plan shows the other too: the same effects, every Screen in both at the
-- same place among them (one not written since, cut at the same layers), and each part drawn the same way.
local function same_cut(was, effects, ranges, whole)
	if not was.effects or not effects then
		return was.effects == effects
	end
	if not alike(was.effects, effects) or not alike(was.whole, whole) then
		return false
	end
	for id, r in ranges do
		local old = was.ranges[id]
		if old and (old.first ~= r.first or old.last ~= r.last
			or (old.root == r.root and not alike(old.slots, r.slots))) then
			return false
		end
	end
	return true
end

-- Whether what a drag or a preview shows of a Screen (`live`, tab/draw.luau) reaches one of its effects. An
-- effect stands where the plan put it, at its own box in its parents' clip, so it wouldn't follow.
local HELD = { hide = "over", maps = "over", boxes = "over", shapes = "over", paints = "at", texts = "at" }
local function reaches(range, live)
	if not range.over then
		range.over, range.at = {}, {}
		for i in range.slots do
			range.at[range.root.nodes[i].id] = true
			for k = 1, i do
				local it = range.root.nodes[k]
				if k + (it.n or 0) >= i then
					range.over[it.id] = true
					if it.mk then -- (the mask beside it that cuts it)
						range.over[it.mk] = true
					end
				end
			end
		end
	end
	for k, of in live do
		if k == "v" then
			continue
		end
		if not HELD[k] then
			return true
		end
		for id in of do
			if range[HELD[k]][id] then
				return true
			end
		end
	end
	return false
end

-- The parts drawn in one go. On a small board with streamed fills that is every part without one, so a
-- stream's frame draws only the parts that show it. Large documents keep per-root draws to stay inside
-- the script's per-call limit.
local function whole_parts(effects, streamed, large)
	local whole = {}
	if effects and #effects > 0 and not large and next(streamed) then
		for pass = 0, #effects do
			whole[pass] = not streamed[pass]
		end
	end
	return whole
end

-- Preserve ancestor clip and opacity stack across a break in paint order.
-- Descendants and the strokes over them go onto the following canvas.
-- The second result: the layers drawn here whose own fill or stroke belongs to another part (see `picked`).
local function segment(root, range, pass)
	if not range or pass < range.first or pass > range.last then
		return
	end
	if range.first == range.last then
		return root
	end
	local part = table.clone(root)
	local moving = range.moving
	part.nodes = {}
	local bare = {}
	for i, it in root.nodes do
		local cut = range.slots[i]
		local slot = range.before[i]
		local last = range.after[i + (it.n or 0)]
		-- Paint a parent's outline after all its descendants, even if
		-- the final child is a transformed group.
		if moving[i] ~= moving[i + (it.n or 0)] then
			last += 1
		end
		local out = it
		if pass < slot or pass > last then
			out = { id = it.id, hidden = true, n = it.n, box = it.box }
		elseif cut or slot ~= pass or (it.stroke and it.n) then
			out = table.clone(it)
			if cut or slot ~= pass then
				out.fill, out.text, out.icon = nil, nil, nil
				out.t = "frame"
			end
			if cut and slot == pass and #it.fill > 1 then
				out.fill = table.clone(it.fill)
				table.remove(out.fill)
			end
			if slot ~= pass then
				out.fx = nil
			end
			if last ~= pass then
				out.stroke = nil
			end
			-- The outer clip stays fixed as the group moves.
			if not moving[i] and range.groupPass and range.groupPass[pass] then
				out.clip = nil
			end
		end
		if not out.hidden and (cut or slot ~= pass or last ~= pass) then
			bare[it.id] = { fill = cut or slot ~= pass, stroke = last ~= pass }
		end
		part.nodes[i] = out
	end
	return part, bare
end

-- What a drag or a preview shows in a part: a picked fill or stroke only where the layer's own is drawn (`bare` from
-- `segment`). Draw puts it on every copy of the layer, and a later part would paint it over the parts under it.
local function picked(live, bare)
	local paints
	for id, look in live and bare and live.paints or {} do
		local no = bare[id]
		if no then
			paints = paints or table.clone(live.paints)
			local mine = table.clone(look)
			if no.fill then
				mine.fill, mine.icon = nil, nil
			end
			if no.stroke then
				mine.stroke = nil
			end
			paints[id] = mine
		end
	end
	if not paints then
		return live
	end
	live = table.clone(live)
	live.paints = paints
	return live
end

-- ZGX applies transform properties after layout. Keep the original canvas
-- coordinates and compensate for an origin at the viewport's top left.
local function container()
	return { absolute = true, left = 0, top = 0, w_full = true, h_full = true, pointer_events = "none" }
end

local function animated(group, children, view, position)
	local doc = Timeline.session.doc
	local b = group.box
	local time, v, pose, x, y
	local function sample()
		local t, camera = position:get(), view:get()
		if t ~= time or camera ~= v then
			time, v = t, camera
			pose = Timeline.pose(doc, group.start, t) or Timeline.REST
			local zoom = if v then v.zoom else 1
			local cx = (if v then v.x else 0) + zoom * (b.x + b.w / 2)
			local cy = (if v then v.y else 0) + zoom * (b.y + b.h / 2)
			local a = math.rad(pose.rotate)
			local cs, sn = math.cos(a) * pose.scale, math.sin(a) * pose.scale
			x = pose.x * zoom + cx * (1 - cs) + cy * sn
			y = pose.y * zoom + cy * (1 - cs) - cx * sn
		end
		return pose
	end
	children.origin = { 0, 0 }
	children.x = function()
		sample()
		return x
	end
	children.y = function()
		sample()
		return y
	end
	children.rotate = function()
		return sample().rotate
	end
	children.scale = function()
		return sample().scale
	end
	children.opacity = function()
		return sample().opacity
	end
	local c = group.clip
	if not c then
		return ui.div(children)
	end
	local function coord(k, n)
		return function()
			local camera = view:get()
			if not camera then
				return 0
			end
			return (if k then camera[k] else 0) + n * camera.zoom
		end
	end
	local left, top = coord("x", c.x), coord("y", c.y)
	children.left = function()
		return -left()
	end
	children.top = function()
		return -top()
	end
	local function clipped(box, radius, child, parent)
		return ui.div({
			absolute = true,
			left = coord(if parent then nil else "x", box.x - (if parent then parent.x else 0)),
			top = coord(if parent then nil else "y", box.y - (if parent then parent.y else 0)),
			w = coord(nil, math.max(box.w, 0)),
			h = coord(nil, math.max(box.h, 0)),
			rounded = if radius then coord(nil, radius) else nil,
			overflow = "hidden",
			pointer_events = "none",
			child,
		})
	end
	local mask = group.masks
	local item = clipped(c, nil, ui.div(children), mask and mask.box)
	while mask do
		item = clipped(mask.box, mask.radius, item, mask.outer and mask.outer.box)
		mask = mask.outer
	end
	return item
end

function G.board(spec, roots, native, did)
	local cache = { n = 0, alive = true, round = 0, uses = {}, due = {}, refs = setmetatable({}, { __mode = "k" }) }
	local ready = ui.use_state(0)
	local timeline, revision, position = Timeline.signals()
	local st = ui.use_state(Motion.playing)
	local sp = ui.use_state(Motion.speed)
	Motion.watch(st, sp)
	local function picture(key)
		if cache["gif/" .. key] then
			ready:set(ready:peek() + 1)
		end
	end
	table.insert(Draw.listeners, picture)
	ui.on_cleanup(function()
		cache.alive = false
		local i = table.find(Draw.listeners, picture)
		if i then
			table.remove(Draw.listeners, i)
		end
	end)
	local visible
	-- The plan of the stack on screen (nil: one drawing, or a stack on its way out), and how often the
	-- cutting has changed. An edit that leaves the cutting alone goes into that plan and the stack stays:
	-- a new canvas has nothing to show until it is drawn, so a new stack is a blank board for a frame.
	local mounted
	local cut = 0
	local latest = {} -- the ranges of the last plan made, mounted or not
	-- What the streamed fills' clock and a drag have to know of a plan.
	local function tell(effects, active, moving, editing)
		table.clear(native)
		native.moving = if not effects then editing else moving
		if not effects or #effects == 0 then
			return
		end
		native.retained = editing
		for id in active do
			native[id] = true
		end
	end
	local function look(list, editing, only)
		local speed = if st:peek() then sp:peek() else 0
		local doc = editing and Timeline.session.doc
		cache.round += 1
		return plan(list, cache, ready, speed, doc and doc.tracks, visible, only)
	end
	-- The mounted plan brought up to the roots as they are. Asked for by whoever comes first, the key or a
	-- Screen's draw (roots.luau writes the item, which draws it, before it wakes the key), so it sets no
	-- state: a changed cutting is a number the key reads after it.
	local function sync()
		local m = mounted
		if not m or (m.rev == roots.rev and m.ready == ready:peek()) then
			return
		end
		m.rev, m.ready = roots.rev, ready:peek()
		-- (for the stack as it was made: opening or closing the timeline is the key's to see, and it
		-- may not be open any more when the key runs)
		local editing = m.editing
		local list = roots:peek()
		local effects, ranges, active, streamed, moving, asks = look(list, editing, true)
		local whole = whole_parts(effects, streamed, Speed.large(list))
		latest = ranges or {}
		if asks or not same_cut(m, effects, ranges, whole) then
			cut += 1
			mounted = nil
			return
		end
		m.ranges = ranges
		for _, parts in m.parts do
			for id in parts do
				if not ranges[id] then
					parts[id] = nil
				end
			end
		end
		tell(effects, active, moving, editing)
	end
	-- While pages arrive one retained drawing owns the whole board.
	-- Keep that drawing behind the native layers during their first tile
	-- upload, then unmount it. Ordinary edits never go through this path.
	local opening = roots.opening == true
	local cover = ui.use_state(opening)
	local handoff = false
	local function key()
		local list = roots:get()
		-- Keep the retained canvas alive as screens arrive. Build the
		-- native paint stack once when their order is complete.
		if opening and roots.opening then return "opening" end
		local editing = timeline:get() == did
		if not editing and not Motion.has_live(list) then
			-- Ordinary boards can keep the original canvas and all its tiles.
			return if opening and not handoff then "opening" else "plain"
		end
		ready:get()
		sync()
		-- A drag can move a subtree, hide it or resize its clip. With an effect in there, use the
		-- editor's transformed drawing until the new layout is committed. Any other drag stays in the
		-- parts: going to one canvas and back tears down every material and its tile cache, and shows
		-- a blank board both times. With the timeline open a drag always goes there.
		for i, item in roots.items:get() do
			if item.live then
				local range = latest[item.id]
				if editing or not range or range.root ~= list[i] or reaches(range, item.live) then
					return "plain"
				end
			end
		end
		local membership = ""
		if editing then visible, membership = visible_screens(list, spec) else visible = nil end
		return (if editing then tostring(revision:get()) .. ":" .. membership else "-")
			.. "/"
			.. cut
			.. "/"
			.. tostring(st:get())
			.. "/"
			.. sp:get()
	end
	local stackNode = ui.presence(key, function(tag)
		mounted = nil
		table.clear(native)
		if tag == "opening" then
			return ui.div({})
		end
		if tag == "plain" then
			native.moving = true
			if not Motion.has_live(roots:peek()) then
				cache.round += 1 -- (no plan is made: no layer uses a mask)
			end
			return if opening and not handoff then ui.div({}) else ui.canvas(spec)
		end
		local speed = if st:peek() then sp:peek() else 0
		local editing = timeline:peek() == did
		local list = roots:peek()
		-- (before the plan: a picture that fails at once counts as news)
		local now = { rev = roots.rev, ready = ready:peek(), editing = editing, parts = {} }
		local effects, ranges, active, streamed, moving = look(list, editing)
		now.effects, now.ranges, now.whole = effects, ranges, whole_parts(effects, streamed, Speed.large(list))
		mounted, latest = now, ranges or {}
		tell(effects, active, moving, editing)
		if next(cache.due) then
			ui.after(0, function()
				local due = cache.due
				cache.due = {}
				for _, ask in due do
					ask()
				end
			end)
		end
		if not effects or #effects == 0 then
			-- A pending mask or reference can leave the first plan empty.
			-- Keep its tiles until a real replacement stack is assembled.
			return if opening and not handoff then ui.div({}) else ui.canvas(spec)
		end
		if opening and cover:peek() then
			handoff = true
			-- Start the grace period after the first stack build gets a
			-- chance to paint. Compiling the GPU effects can take a frame.
			ui.after(16, function()
				if cache.alive then
					ui.after(180, function()
						if cache.alive then cover:set(false) end
					end)
				end
			end)
		end
		-- What drags show, for the parts drawn in one go: those don't follow the items, which change at
		-- every frame of a stream.
		local lives = next(now.whole) and ui.computed(function()
			local out = {}
			for _, item in roots.items:get() do
				if item.live then
					out[item.id] = item.live
				end
			end
			return out
		end)
		local elapsed = Motion.elapsed()
		local kids = container()
		local stack, group = kids, nil
		for pass = 0, #effects do
			local e = effects[pass]
			if e then
				if e.start then
					group, stack = e, container()
				elseif e.stop then
					table.insert(kids, animated(group, stack, spec.view, position))
					group, stack = nil, kids
				else
					table.insert(stack, element(e, spec.view, speed, elapsed))
				end
			end
			local layer = table.clone(spec)
			layer.id = spec.id .. "-part-" .. pass
			layer.pointer_events = "none"
			-- Do not clone the scene again each time a streamed fill changes: a
			-- Screen's part is kept until the Screen is another table. One entry a
			-- Screen, by its id: the stack outlives many edits.
			local parts = {}
			table.insert(now.parts, parts)
			local function part_of(root)
				-- (a stack on its way out goes on showing its own Screens)
				local range = now.ranges[root.id]
				if not range then
					return nil
				end
				local kept = parts[root.id]
				if not kept or kept.root ~= range.root then
					local part, bare = segment(range.root, range, pass)
					kept = { root = range.root, part = part or false, bare = bare }
					parts[root.id] = kept
				end
				return kept.part, kept.bare
			end
			layer.draw_item = function(c, item)
				local root = roots:full(item)
				if not root then
					return
				end
				sync()
				local part, bare = part_of(root)
				if part then
					Motion.board(Draw.draw_root, c, part, picked(item.live or false, bare))
				end
			end
			if now.whole[pass] then
				layer.each, layer.draw_item = nil, nil
				layer.draw = function(c)
					local list, live = roots:get(), lives:get()
					sync()
					for _, root in list do
						local part, bare = part_of(root)
						if part then
							Motion.board(Draw.draw_root, c, part, picked(live[root.id] or false, bare))
						end
					end
				end
			end
			table.insert(stack, ui.canvas(layer))
		end
		return ui.div(kids)
	end, { absolute = true, left = 0, top = 0, w_full = true, h_full = true, pointer_events = "none" })
	if not opening then return stackNode end
	local first = table.clone(spec)
	first.id = spec.id .. "-opening"
	first.pointer_events = "none"
	return ui.div({
		absolute=true, left=0, top=0, w_full=true, h_full=true, pointer_events="none",
		ui.presence(function() return cover:get() end, function(visible)
			return if visible then ui.canvas(first) else ui.div({})
		end, {absolute=true,left=0,top=0,w_full=true,h_full=true,pointer_events="none"}),
		stackNode,
	})
end
return G
