--!nonstrict
-- Lane 12: the Image section under Properties for a layer with an image fill
-- (the format's fill crop editor). The whole picture is shown with the crop's box
-- over it: drag inside to move it, drag a corner or side to resize, or use
-- the arrow keys on the focused picture (Shift for larger steps, Alt to
-- resize from the bottom right). The fill mode (Fill, Fit, Stretch), ratio
-- presets, X, Y, W, H in percent of the picture, Reset and Replace sit
-- beside it. The original pixels stay stored; the crop is the fill's the file format
-- `transform` (engine/image_crop.luau), one undo step per change.

local ui = require("./pointer").ui
local Crop = require("../engine/image_crop")
local Draw = require("./draw")
local zeron = require("../zeron")("design-lab")

-- A layer's stored node, read for this section only: straight from the service and quiet when
-- the layer is gone (an undo or replace the board hasn't caught up with), where the source's
-- own read would toast an error. Falls back to the source without a service.
local function read_node(ctx: any, id: string, done: (info: any?) -> ())
	local ok, svc = pcall(function()
		return zeron.service()
	end)
	if ok and svc and type(ctx.source.did) == "string" then
		svc:call("node", { did = ctx.source.did, id = id }):after(function(r: any)
			done(if type(r) == "table" then r else nil)
		end, function()
			done(nil)
		end)
	elseif ctx.source.node then
		ctx.source.node(id, done)
	end
end

type Node = any

local M = {}

local PAD = 8 -- the picture's margin inside the editor
local HANDLE = 10 -- the hit size of a handle, in editor points
local NUDGE, NUDGE_BIG = 0.01, 0.1

M.RATIOS = {
	{ value = "free", label = "Free", tip = "Free ratio" },
	{ value = "layer", label = "Layer", tip = "The layer's ratio" },
	{ value = "1:1", label = "1:1", tip = "Square" },
	{ value = "4:3", label = "4:3", tip = "4:3" },
	{ value = "16:9", label = "16:9", tip = "16:9" },
}

-- The topmost enabled image paint of a raw fill value: (index, paint, list).
function M.image_paint(fill: any): (number?, any?, { any })
	local list: { any }
	if type(fill) == "table" and fill[1] == nil and next(fill) ~= nil then
		list = { fill }
	elseif type(fill) == "table" then
		list = fill
	else
		list = {}
	end
	for i = #list, 1, -1 do
		local p = list[i]
		if type(p) == "table" and p.type == "image" and p.enabled ~= false then
			return i, p, list
		end
	end
	return nil, nil, list
end

-- The transform for `crop` replacing `old` (a fill's transform): a turned,
-- skewed or mirrored matrix keeps its turn, with its shown region moved from
-- the upright box it was read as to `crop`; an upright one is rewritten.
function M.transform_for(old: any, crop: Crop.Crop): { number }?
	local from, approx = Crop.from_transform(old)
	if approx and from then
		return Crop.retarget(old, from, crop)
	end
	return Crop.to_transform(if Crop.is_full(crop) then nil else crop)
end

-- Reset: the whole picture, keeping a turn or mirror.
function M.reset_transform(old: any): { number }?
	return M.transform_for(old, { x = 0, y = 0, w = 1, h = 1 })
end

function M.same(a: any, b: any): boolean
	if a == nil or b == nil then
		return a == b
	end
	if type(a) ~= "table" or type(b) ~= "table" or #a ~= #b then
		return false
	end
	for i = 1, #a do
		if math.abs((tonumber(a[i]) or 0) - (tonumber(b[i]) or 0)) > 1e-6 then
			return false
		end
	end
	return true
end

-- The raw fill with paint `i` given a new crop and/or mode (pure).
function M.with(fill: any, i: number, crop: Crop.Crop?, mode: string?): any
	local _, _, list = M.image_paint(fill)
	local single = type(fill) == "table" and fill[1] == nil
	local out = table.clone(list)
	local p = table.clone(out[i])
	if crop ~= nil then
		p.transform = M.transform_for(p.transform, crop)
	end
	if mode ~= nil then
		p.mode = mode
	end
	out[i] = p
	return if single and #out == 1 then out[1] else out
end

-- The image paint of a scene item (what the board draws): its `img:` key.
local function scene_image(it: any): (string?, any?)
	for i = #(it.fill or {}), 1, -1 do
		local p = it.fill[i]
		if p.k == "image" then
			local key = if type(p.src) == "string" then string.match(p.src, "^img:(.+)$") else nil
			return key, p
		end
	end
	return nil, nil
end

-- Which handle a point (picture-normalized u, v) is on: "move", a side or
-- corner name, or nil. `tu`, `tv`: the handle's hit size in normalized units.
function M.hit(crop: Crop.Crop, u: number, v: number, tu: number, tv: number): string?
	local x0, y0, x1, y1 = crop.x, crop.y, crop.x + crop.w, crop.y + crop.h
	local near_l, near_r = math.abs(u - x0) <= tu, math.abs(u - x1) <= tu
	local near_t, near_b = math.abs(v - y0) <= tv, math.abs(v - y1) <= tv
	local in_x = u >= x0 - tu and u <= x1 + tu
	local in_y = v >= y0 - tv and v <= y1 + tv
	if not (in_x and in_y) then
		return nil
	end
	local h = ""
	if near_t then
		h ..= "n"
	elseif near_b then
		h ..= "s"
	end
	if near_l then
		h ..= "w"
	elseif near_r then
		h ..= "e"
	end
	if h ~= "" then
		return h
	end
	if u >= x0 and u <= x1 and v >= y0 and v <= y1 then
		return "move"
	end
	return nil
end

local CURSORS = { n = "ns-resize", s = "ns-resize", e = "ew-resize", w = "ew-resize", ne = "nesw-resize", sw = "nesw-resize", nw = "nwse-resize", se = "nwse-resize", move = "move" }

-- The ratio a preset asks for (picture pixels w / h), or nil for free.
function M.ratio(preset: string, layer_w: number?, layer_h: number?): number?
	if preset == "layer" then
		return if layer_w and layer_h and layer_w > 0 and layer_h > 0 then layer_w / layer_h else nil
	end
	local a, b = string.match(preset, "^(%d+):(%d+)$")
	if a then
		return tonumber(a) / tonumber(b)
	end
	return nil
end

-- The Fill picker's preview of a stored picture (a local or linked file the
-- picker can't load by URL): the picture as the fill shows it, crop and mode
-- applied, in the preview box.
function M.thumb(source: any, url: string, paint: any): Node
	return ui.component(function(): Node
		-- (a state holds no userdata: the picture's key, the Bitmap stays in Draw.images)
		local bitmap = ui.use_state(nil :: any)
		ui.effect(function()
			local ok, svc = pcall(function(): any
				return require("../zeron")("design-lab").service()
			end)
			if not ok or not svc then
				bitmap:set(false)
				return
			end
			svc:call("p12_media", { did = source and source.did, url = url }):after(function(info: any)
				local key = type(info) == "table" and info.key
				if not key then
					bitmap:set(false)
					return
				end
				if Draw.images[key] ~= nil then
					bitmap:set(key)
					return
				end
				Draw.ensure({ key }, function()
					bitmap:set(if Draw.images[key] ~= nil then key else false)
				end)
			end, function()
				bitmap:set(false)
			end)
		end)
		return ui.canvas {
			id = "picker-image-preview",
			w_full = true,
			h_full = true,
			draw = function(c: any, cw: number, ch: number)
				local k = bitmap:get()
				local b = if type(k) == "string" then Draw.images[k] else nil
				local ok, iw, ih = pcall(function()
					return b.w, b.h
				end)
				if not ok or type(iw) ~= "number" then
					c:rect(cw / 2 - 3, ch / 2 - 3, 6, 6, "#80808066", 3)
					return
				end
				local crop = Crop.from_transform(paint and paint.transform)
				local image, shown = Crop.place(cw, ch, iw, ih, crop, paint and paint.mode)
				if not image or not shown then
					return
				end
				c:clip(ui.path():rect(shown.x, shown.y, shown.w, shown.h, 0))
				pcall(c.image, c, b, image.x, image.y, image.w, image.h, { fit = "fill" })
				c:restore()
			end,
		}
	end)({})
end

-- The section for one selected layer (nil when it has no image fill).
function M.section(ctx: any, id: string): Node?
	local api = ctx.api and ctx.api()
	local ix = api and api.index and api.index:peek()
	local n = ix and ix.by[id]
	if not n then
		return nil
	end
	local key, scene_p = scene_image(n.it)
	if not scene_p then
		return nil
	end
	local L, Kit = ctx.L, ctx.Kit
	local box = n.it.box or { w = 0, h = 0 }
	return ui.component(function(): Node
		local raw = ui.use_state(nil :: any) -- the node's stored fill, read from the service
		local live = ui.use_state(nil :: any) -- the crop while a handle moves
		local ratio = ui.use_state("free")
		-- (true once the picture is loaded; the Bitmap itself stays in Draw.images)
		local bitmap = ui.use_state(if key and Draw.images[key] ~= nil then true else nil)
		local function picture(): any
			return if bitmap:get() and key then Draw.images[key] else nil
		end
		local size = { w = 1, h = 1 }
		ui.effect(function()
			local _ = if ctx.source.roots then ctx.source.roots:get() else nil
			-- (a layer gone from the board, e.g. replaced or deleted, is not read: that would
			-- toast an error while this section still shows it)
			local now = api and api.index and api.index:get()
			if now and not now.by[id] then
				return
			end
			read_node(ctx, id, function(info: any?)
				raw:set(if type(info) == "table" and type(info.node) == "table" then info.node.fill else false)
			end)
		end)
		if key and bitmap:peek() == nil then
			Draw.ensure({ key }, function()
				bitmap:set(Draw.images[key] ~= nil)
			end)
		end
		local function current(): (number?, any?, Crop.Crop)
			local fill = raw:get()
			local i, p = M.image_paint(fill)
			local c = (p and Crop.from_transform(p.transform)) or { x = 0, y = 0, w = 1, h = 1 }
			return i, p, Crop.clamp(c)
		end
		local function commit(crop: Crop.Crop?, mode: string?, label: string)
			local fill = raw:peek()
			local i = M.image_paint(fill)
			if not i then
				ctx.toast("This layer's image fill changed", "Select it again.", "danger")
				return
			end
			local next_fill = M.with(fill, i, if crop then Crop.clamp(crop) else nil, mode)
			raw:set(next_fill)
			ctx.edit({ { op = "update", id = id, props = { fill = next_fill } } }, label)
		end
		local function pixels(): (number, number)
			local b = picture()
			local ok, w, h = pcall(function()
				return b.w, b.h
			end)
			if ok and type(w) == "number" and w > 0 then
				return w, h
			end
			return math.max(1, box.w), math.max(1, box.h)
		end
		-- The picture's place in the editor (contain, with a margin).
		local function frame(): (number, number, number, number)
			local iw, ih = pixels()
			local aw, ah = math.max(1, size.w - 2 * PAD), math.max(1, size.h - 2 * PAD)
			local s = math.min(aw / iw, ah / ih)
			local w, h = iw * s, ih * s
			return PAD + (aw - w) / 2, PAD + (ah - h) / 2, w, h
		end
		local function shown(): Crop.Crop
			local c = live:get()
			if c then
				return c
			end
			local _, _, cur = current()
			return cur
		end
		local function aspect(): number?
			local w, h = tonumber(box.w), tonumber(box.h)
			return M.ratio(ratio:get(), w, h)
		end
		local drag: any = nil
		local function uv(e: any): (number, number)
			local fx, fy, fw, fh = frame()
			return (e.local_x - fx) / fw, (e.local_y - fy) / fh
		end
		local canvas = ui.canvas {
			absolute = true,
			left = 0,
			top = 0,
			w_full = true,
			h_full = true,
			pointer_events = "none",
			draw = function(c: any, cw: number, ch: number)
				size.w, size.h = cw, ch
				local b = picture()
				local fx, fy, fw, fh = frame()
				if b and b ~= false then
					pcall(c.image, c, b, fx, fy, fw, fh, { fit = "fill" })
				else
					c:rect(fx, fy, fw, fh, "#8080801f")
				end
				local cr = shown()
				local x0, y0 = fx + cr.x * fw, fy + cr.y * fh
				local w, h = cr.w * fw, cr.h * fh
				local dim = "#00000080"
				c:rect(fx, fy, fw, math.max(0, y0 - fy), dim)
				c:rect(fx, y0 + h, fw, math.max(0, fy + fh - y0 - h), dim)
				c:rect(fx, y0, math.max(0, x0 - fx), h, dim)
				c:rect(x0 + w, y0, math.max(0, fx + fw - x0 - w), h, dim)
				if drag then
					for k = 1, 2 do
						c:line(x0 + w * k / 3, y0, x0 + w * k / 3, y0 + h, "#ffffff59", 1)
						c:line(x0, y0 + h * k / 3, x0 + w, y0 + h * k / 3, "#ffffff59", 1)
					end
				end
				c:stroke(ui.path():rect(x0 + 0.5, y0 + 0.5, math.max(0, w - 1), math.max(0, h - 1), 0), "#ffffff", 1)
				c:stroke(ui.path():rect(x0 - 0.5, y0 - 0.5, w + 1, h + 1, 0), "#00000066", 1)
				for _, p in { { x0, y0 }, { x0 + w, y0 }, { x0, y0 + h }, { x0 + w, y0 + h } } do
					c:rect(p[1] - 4, p[2] - 4, 8, 8, "#ffffff", 1)
					c:stroke(ui.path():rect(p[1] - 4, p[2] - 4, 8, 8, 1), "#0000004d", 1)
				end
			end,
		}
		local cursor = ui.use_state("default")
		local function nudge(k: any): boolean?
			local key_name = k.key
			local d = if k.shift then NUDGE_BIG else NUDGE
			local dx, dy = 0, 0
			if key_name == "ArrowLeft" then
				dx = -d
			elseif key_name == "ArrowRight" then
				dx = d
			elseif key_name == "ArrowUp" then
				dy = -d
			elseif key_name == "ArrowDown" then
				dy = d
			elseif key_name == "Escape" and live:peek() then
				live:set(nil)
				return true
			else
				return nil
			end
			local _, _, cur = current()
			local iw, ih = pixels()
			local nc = Crop.drag(cur, if k.alt then "se" else "move", dx, dy, aspect(), iw, ih)
			commit(nc, nil, "Crop image")
			return true
		end
		local editor = ui.div {
			id = "image-crop-editor",
			label = "Crop. Drag the box or its handles; arrow keys move it, Alt with arrows resizes it.",
			focusable = true,
			w_full = true,
			h = 148,
			rounded = 8,
			bg = L.field,
			overflow = "hidden",
			cursor = function(): string
				return cursor:get()
			end,
			focus = { outline = 2, outline_color = L.accent },
			on_key = nudge,
			on_press = function(e: any)
				local u, v = uv(e)
				local _, _, fw, fh = frame()
				local start = shown()
				local h = M.hit(start, u, v, HANDLE / 2 / fw, HANDLE / 2 / fh)
				if not h then
					-- Outside the box: a new box drawn from here.
					local cu, cv = math.clamp(u, 0, 1), math.clamp(v, 0, 1)
					start = Crop.clamp({ x = cu, y = cv, w = Crop.MIN, h = Crop.MIN })
					h = "se"
				end
				drag = { handle = h, u = u, v = v, start = start }
				live:set(start)
			end,
			on_pointer_move = function(e: any)
				local u, v = uv(e)
				if not drag then
					local _, _, fw, fh = frame()
					local h = M.hit(shown(), u, v, HANDLE / 2 / fw, HANDLE / 2 / fh)
					cursor:set(CURSORS[h or ""] or "crosshair")
					return
				end
				local iw, ih = pixels()
				live:set(Crop.drag(drag.start, drag.handle, u - drag.u, v - drag.v, aspect(), iw, ih))
			end,
			on_release = function(_e: any)
				if not drag then
					return
				end
				drag = nil
				local c = live:peek()
				live:set(nil)
				if c then
					commit(c, nil, "Crop image")
				end
			end,
			canvas,
		}
		local function pct(get: (c: Crop.Crop) -> number, set: (c: Crop.Crop, v: number) -> Crop.Crop, lbl: string, tip: string): Node
			return Kit.num(L, {
				id = `image-crop-{string.lower(lbl)}`,
				label = lbl,
				tip = tip,
				unit = "%",
				min = 0,
				max = 100,
				get = function(): number?
					local c = shown()
					return math.floor(get(c) * 1000 + 0.5) / 10
				end,
				set = function(v: number)
					local _, _, cur = current()
					commit(set(cur, v / 100), nil, "Crop image")
				end,
			})
		end
		local fields = {
			Kit.pair(
				pct(function(c)
					return c.x
				end, function(c, v)
					return { x = v, y = c.y, w = c.w, h = c.h }
				end, "X", "Crop left, % of the picture"),
				pct(function(c)
					return c.y
				end, function(c, v)
					return { x = c.x, y = v, w = c.w, h = c.h }
				end, "Y", "Crop top, % of the picture")
			),
			Kit.pair(
				pct(function(c)
					return c.w
				end, function(c, v)
					return { x = math.min(c.x, 1 - v), y = c.y, w = v, h = c.h }
				end, "W", "Crop width, % of the picture"),
				pct(function(c)
					return c.h
				end, function(c, v)
					return { x = c.x, y = math.min(c.y, 1 - v), w = c.w, h = v }
				end, "H", "Crop height, % of the picture")
			),
		}
		local mode_seg = Kit.seg(L, {
			value = function(): any
				local _, p = current()
				return (p and p.mode) or "cover"
			end,
			options = { { value = "cover", label = "Fill" }, { value = "contain", label = "Fit" }, { value = "stretch", label = "Stretch" } },
			commit = function(v: any)
				commit(nil, v, "Image mode")
			end,
		})
		local ratio_seg = Kit.seg(L, {
			value = function(): any
				return ratio:get()
			end,
			options = M.RATIOS,
			commit = function(v: any)
				ratio:set(v)
				local a = M.ratio(v, tonumber(box.w), tonumber(box.h))
				if a then
					local _, _, cur = current()
					local iw, ih = pixels()
					commit(Crop.with_aspect(cur, a, iw, ih), nil, "Crop ratio")
				end
			end,
		})
		local actions = {
			Kit.icon_btn(L, {
				id = "image-replace",
				icon = "image",
				label = "Replace image",
				size = 20,
				on_click = function()
					require("./media_clipboard").replace(ctx, id, function(url: string)
						local fill = raw:peek()
						local i = M.image_paint(fill)
						if not i then
							return
						end
						local _, _, list = M.image_paint(fill)
						local p = table.clone(list[i])
						p.url = url
						p.transform = nil
						local out = table.clone(list)
						out[i] = p
						local value = if type(fill) == "table" and fill[1] == nil then p else out
						raw:set(value)
						ctx.edit({ { op = "update", id = id, props = { fill = value } } }, "Replace image")
					end)
				end,
			}),
			Kit.icon_btn(L, {
				id = "image-crop-reset",
				icon = "refresh",
				label = "Reset crop",
				size = 20,
				on_click = function()
					commit({ x = 0, y = 0, w = 1, h = 1 }, nil, "Reset crop")
				end,
			}),
		}
		return ui.presence(function(): string
			local fill = raw:get()
			if fill == nil then
				return "loading"
			end
			return if M.image_paint(fill) then "image" else "none"
		end, function(which: string): Node
			if which == "none" then
				return ui.div { h = 0 }
			end
			local body: { Node } = { editor }
			if which == "image" then
				table.insert(body, mode_seg)
				table.insert(body, ratio_seg)
				for _, f in fields do
					table.insert(body, f)
				end
			end
			local col: any = { id = "image-section", w_full = true, gap = 6 }
			for _, b in body do
				table.insert(col, b)
			end
			return Kit.section(L, "Image", actions, { ui.column(col) })
		end, { w_full = true })
	end)({})
end

return M
