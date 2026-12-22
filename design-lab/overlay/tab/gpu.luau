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

local function compile(key, name, preset, values)
	if programs[key] then
		return programs[key]
	end
	if failed[key] or count >= 128 then
		return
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
local function reference(cache, ready, root, at, layer, kind)
	local entries = cache.refs[root.nodes]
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

local function descriptor(id, cache, ready, root, at, layer)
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
	local program = compile(base .. "\n" .. (values or ""), name, tonumber(preset), values)
	if not program then
		return
	end
	local bitmap, contour
	if available[name] == "Image" then
		local kind = require("./gpu_src/" .. name).reference
		if kind then
			bitmap = reference(cache, ready, root, at, layer, kind)
			if not bitmap or bitmap == "failed" then
				return
			end
		end
	elseif available[name] == "Shape" then
		local k = (if glyph then "g:" else "m:") .. (text or "")
		if cache[k] == nil then
			if cache.n >= 16 then
				return
			end
			cache.n += 1
			cache[k] = false
			ui.after(0, function()
				Motion.mask(text, glyph, function(b, encoded)
					if not cache.alive then
						return
					end
					if b then
						cache[k] = { bitmap = b, contour = encoded }
						ready:set(ready:peek() + 1)
					end
				end)
			end)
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
	for i, root in list do
		local it = root.nodes and root.nodes[1]
		local b = it and it.box
		if not b or it.xf or not it.clip or
			(b.x*v.zoom+v.x < w+32 and (b.x+b.w)*v.zoom+v.x > -32
			and b.y*v.zoom+v.y < h+32 and (b.y+b.h)*v.zoom+v.y > -32) then
			selected[root.id] = true
			table.insert(ids, tostring(i))
		end
	end
	return selected, table.concat(ids, ",")
end

local function plan(list, cache, ready, speed, tracks, visible)
	local effects, ranges, active, skipped = {}, {}, {}, {}
	local paints, groups = 0, 0
	local streamed, moving = {}, {}
	for _, root in list do
		local parents = {}
		local group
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
					masks = up and up.masks, last = i + (it.n or 0) }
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
				local e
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
						e = descriptor(p.live, cache, ready, root, i, j)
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
			if group and group.last == i then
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
	return effects, ranges, active, streamed, moving
end

-- Preserve ancestor clip and opacity stack across a break in paint order.
-- Descendants and the strokes over them go onto the following canvas.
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
		part.nodes[i] = out
	end
	return part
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
	local cache = { n = 0, alive = true, refs = setmetatable({}, { __mode = "k" }) }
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
	-- Membership is valid only for this exact layout. A streamed
	-- bitmap (including a static material) alone never splits a root.
	local unsplit = setmetatable({}, { __mode = "k" })
	-- While pages arrive one retained drawing owns the whole board.
	-- Keep that drawing behind the native layers during their first tile
	-- upload, then unmount it. Ordinary edits never go through this path.
	local opening = roots.opening == true
	local cover = ui.use_state(opening)
	local handoff = false
	local visible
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
		-- A drag can move a subtree, hide it or resize its clip. Use the
		-- editor's transformed drawing until the new layout is committed.
		-- An ordinary, unsplit screen can stay in its retained pass
		-- during edits. Reverting the entire board to one canvas tears
		-- down every material and its tile cache on the first drag.
		for i, item in roots.items:get() do
			if item.live and (editing or not unsplit[list[i]]) then
				return "plain"
			end
		end
		local membership = ""
		if editing then visible, membership = visible_screens(list, spec) else visible = nil end
		return (if editing then tostring(revision:get()) .. ":" .. membership else "-")
			.. "/"
			.. tostring(roots.rev)
			.. "/"
			.. ready:get()
			.. "/"
			.. tostring(st:get())
			.. "/"
			.. sp:get()
	end
	local stackNode = ui.presence(key, function(tag)
		table.clear(native)
		if tag == "opening" then
			return ui.div({})
		end
		if tag == "plain" then
			native.moving = true
			return if opening and not handoff then ui.div({}) else ui.canvas(spec)
		end
		local speed = if st:peek() then sp:peek() else 0
		local editing = timeline:peek() == did
		local doc = editing and Timeline.session.doc
		local snapshot = roots:peek()
		local effects, ranges, active, streamed, moving = plan(snapshot, cache, ready, speed, doc and doc.tracks, visible)
		native.moving = if not effects then editing else moving
		if not effects or #effects == 0 then
			-- A pending mask or reference can leave the first plan empty.
			-- Keep its tiles until a real replacement stack is assembled.
			return if opening and not handoff then ui.div({}) else ui.canvas(spec)
		end
		if opening and not handoff then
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
		-- On mixed boards only passes containing a streamed fill
		-- should follow per-frame updates to roots.items. Large documents
		-- keep per-root draws to stay inside the script's per-call limit.
		local large = Speed.large(snapshot)
		table.clear(unsplit)
		if large and not editing then
			for _, range in ranges do
				if range.first == range.last then
					unsplit[range.root] = true
				end
			end
		end
		local elapsed = Motion.elapsed()
		local kids = container()
		local stack, group = kids, nil
		native.retained = editing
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
			-- Do not clone the scene again each time a streamed fill
			-- changes. The presence key invalidates parts on root edits.
			local parts = {}
			layer.draw_item = function(c, item)
				local root = roots:full(item)
				if not root or (ranges[root.id] and ranges[root.id].root ~= root) then
					return
				end
				local part = parts[root]
				if part == nil then
					part = segment(root, ranges[root.id], pass) or false
					parts[root] = part
				end
				if part then
					Motion.board(Draw.draw_root, c, part, item.live or false)
				end
			end
			if next(streamed) and not streamed[pass] and not large then
				layer.each, layer.draw_item = nil, nil
				layer.draw = function(c)
					for _, root in snapshot do
						local part = segment(root, ranges[root.id], pass)
						if part then
							Motion.board(Draw.draw_root, c, part, false)
						end
					end
				end
			end
			table.insert(stack, ui.canvas(layer))
		end
		for id in active do
			native[id] = true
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
