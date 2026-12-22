-- The Design canvas's camera extras (version 2.0.2 parity, lane 04): the
-- zoom tool held on Z (click zooms in at the pointer, Alt+click out, a drag
-- zooms to the region) with a magnifier badge at the pointer, momentum after
-- pans, the wheel preferences, eased zoom commands, the pixel grid, pixel
-- rounding and the snapping preferences. canvas.luau calls in at a few
-- hooks (parity/p04_camera.py); everything else lives here.
--
-- Camera commands reuse wheel.luau's eased, cursor-anchored animation (its
-- frame pacing and log-space steps are what keep zoom sharp and still), so a
-- zoom to 200 % or a region moves exactly like a wheel notch and lands on
-- the exact view. Reduced motion (system, "Reduce agent animations", or
-- the camera's own preference) makes every move a jump.
local ui = require("./pointer").ui
local Prefs = require("./cam_prefs")
local CamMath = require("./cam_math")
local Glide = require("./cam_glide")

local M = {}
M.prefs = Prefs
M.math = CamMath

-- Reduced motion for camera moves: the preference, or the window's
-- (agent_fx: the system setting or "Reduce agent animations").
function M.reduced(): boolean
	if Prefs.peek("reduce_motion") then
		return true
	end
	-- (required inside a closure: a bare require passed to pcall loses the module's relative context in Zeron)
	local ok, AgentFx = pcall(function(): any
		return require("./agent_fx")
	end)
	return ok and type(AgentFx) == "table" and AgentFx.reduced() == true
end

-- Hooks for canvas.luau's move, resize and draw code.
function M.snap_objects(): boolean
	return Prefs.peek("snap_objects")
end
function M.px(v: number): number
	return CamMath.px(v, Prefs.peek("snap_pixels"))
end
function M.move_delta(dx: number, dy: number, from: { number }): (number, number)
	return CamMath.move_delta(dx, dy, from, Prefs.peek("snap_pixels"))
end
function M.draw_rect(x0: number, y0: number, w: number, h: number): { number }
	return CamMath.draw_rect(x0, y0, w, h, Prefs.peek("snap_pixels"))
end
function M.draw_line(x0: number, y0: number, x1: number, y1: number): { number }
	return CamMath.draw_line(x0, y0, x1, y1, Prefs.peek("snap_pixels"))
end
-- Places a drawn line node: sets its size and path, returns its x, y.
function M.line_place(node: any, l: { number }): (number, number)
	local x, y, w, h, geometry = CamMath.line_box(l, Prefs.peek("snap_pixels"))
	node.width, node.height, node.geometry = w, h, geometry
	return x, y
end
function M.snap_box(Model: any, m: { number }, t: any, thr: number, no_x: boolean?, no_y: boolean?): (number, number)
	if Prefs.peek("snap_spacing") then
		return Model.snap_box(m, t, thr, no_x, no_y)
	end
	return CamMath.snap_edges(Model, m, t, thr, no_x, no_y)
end
-- Smart guides with or without their gap measurements.
function M.guides(g: any): any
	if g and not Prefs.peek("spacing_hints") then
		g.gaps = {}
	end
	return g
end
function M.nudge(big: boolean): number
	return Prefs.peek(if big then "big_nudge" else "small_nudge")
end

-- The toast the toggles show (the format's "Pixel grid visible" etc.).
local TOASTS = {
	pixel_grid = { "Pixel grid visible", "Pixel grid hidden" },
	snap_pixels = { "Snap to pixel grid enabled", "Snap to pixel grid disabled" },
	snap_objects = { "Snap to objects enabled", "Snap to objects disabled" },
}
function M.toggle(key: string): boolean
	local on = Prefs.toggle(key)
	local t = TOASTS[key]
	if t then
		pcall(function()
			require("./toast").show({ title = if on then t[1] else t[2] })
		end)
	end
	return on
end

-- Canvas settings shown in the properties panel with nothing selected (the
-- shell opens the panel for it, as for the brief). One per window.
local panel_state: any = nil
function M.prefs_panel(): any
	if not panel_state then
		local okc, st = pcall(function(): any
			return ui.state("design.camera_prefs_panel", false)
		end)
		if okc and st then
			panel_state = st
		else
			local v = false
			panel_state = {
				get = function(_self: any): boolean
					return v
				end,
				peek = function(_self: any): boolean
					return v
				end,
				set = function(_self: any, x: boolean)
					v = x
				end,
			}
		end
	end
	return panel_state
end

-- The grid's strength at full fade (the format's 15 %).
M.GRID_ALPHA = 0.15

local function is_quote(k: any): boolean
	return k.key == "'" or k.key == '"' or k.code == "Quote"
end

-- attach(o): one canvas's camera. o = { view, size, present, cancel_wheel,
-- wheel, lo, hi, look, tab_id, insets? } (insets(): what the floating panels
-- cover, { l, t, r, b }, left out when zooming to a region).
function M.attach(o: any): any
	local view, size = o.view, o.size
	local cam: any = {}
	local held = ui.use_state(false) -- Z down: the zoom tool
	local tool = ui.use_state(nil :: any) -- { x, y, alt, rect? } in panel points
	local zdrag: any = nil

	local glide = Glide.new(ui, view, o.present, function(): boolean
		return Prefs.peek("momentum") and not M.reduced()
	end)

	function cam.stop()
		glide.cancel()
	end
	-- Everything that could still move the camera: a glide, an eased wheel
	-- or command zoom, a zoom tool drag. Pages call this before switching.
	function cam.cancel()
		glide.cancel()
		o.cancel_wheel()
		zdrag = nil
		if tool:peek() and tool:peek().rect then
			tool:set(nil)
		end
	end
	function cam.dispose()
		glide.cancel()
	end

	-- Go to a view: eased along wheel.luau's path unless reduced motion or a
	-- pure pan, exact at the end.
	function cam.go(x: number, y: number, zoom: number, animate: boolean?)
		local v = view:peek()
		zoom = math.clamp(zoom, o.lo, o.hi)
		glide.cancel()
		if not v then
			o.present(x, y, zoom)
			return
		end
		o.cancel_wheel()
		local fx, fy = CamMath.fixed_point(v, { x = x, y = y, zoom = zoom })
		if animate ~= false and not M.reduced() and fx and fy then
			o.wheel(zoom / v.zoom, fx, fy)
			return
		end
		o.present(x, y, zoom)
	end

	-- Zoom to z about panel point (ax, ay) (default: the panel's middle).
	function cam.zoom_to(z: number, ax: number?, ay: number?, animate: boolean?)
		local v = view:peek()
		if not v then
			return
		end
		local s = size:peek()
		local x, y, zz = CamMath.anchored(v, math.clamp(z, o.lo, o.hi), ax or s.w / 2, ay or s.h / 2)
		cam.go(x, y, zz, animate)
	end

	-- Zoom to Canvas rect r = { x, y, w, h }, filling the panel.
	function cam.zoom_region(r: { number }, animate: boolean?)
		local v = view:peek()
		local s = size:peek()
		if not v or s.w <= 0 or s.h <= 0 then
			return
		end
		local ins = nil
		if type(o.insets) == "function" then
			local okc, got = pcall(o.insets)
			ins = if okc then got else nil
		end
		local x, y, z = CamMath.region(r, s.w, s.h, o.lo, o.hi, v.zoom, ins)
		cam.go(x, y, z, animate)
	end

	-- The wheel, per the preferences (the format's input handler; cam_math).
	function cam.on_wheel(e: any, wheel: (number, number, number) -> (), pan: (number, number) -> ())
		glide.cancel()
		local kind, a, b = CamMath.wheel_action(e, {
			wheel_zoom = Prefs.peek("wheel_zoom"),
			invert_zoom = Prefs.peek("invert_zoom"),
		})
		if kind == "zoom" then
			if view:peek() then
				wheel(a, e.local_x, e.local_y)
			end
		elseif a ~= 0 or (b or 0) ~= 0 then
			pan(a, b or 0)
		end
	end

	-- Pans: begin at the press, a sample per move, fling at the release.
	function cam.begin()
		glide.begin()
	end
	function cam.sample(dx: number, dy: number)
		glide.sample(dx, dy)
	end
	function cam.fling(kind: string?): boolean
		return glide.release(nil, kind)
	end
	function cam.gliding(): boolean
		return glide.active()
	end

	-- Keys: Z held is the zoom tool; Shift+' the pixel grid; Ctrl+Shift+'
	-- snap to pixel grid (the format's).
	function cam.key(k: any): boolean
		if k.editing then
			return false
		end
		if is_quote(k) and k.shift and not k.alt then
			M.toggle(if k.cmd then "snap_pixels" else "pixel_grid")
			return true
		end
		local key = k.key
		if (key == "z" or key == "Z") and not k.cmd and not k.shift then
			if not held:peek() then
				held:set(true)
			end
			return true
		end
		return false
	end
	function cam.key_up(name: any)
		if (name == "z" or name == "Z") and held:peek() then
			held:set(false)
			if not zdrag then
				tool:set(nil)
			end
		end
	end
	function cam.blur()
		held:set(false)
		zdrag = nil
		tool:set(nil)
	end
	function cam.zooming(): boolean
		return held:peek() or zdrag ~= nil
	end

	-- Pointer: while Z is held the zoom tool takes the press.
	function cam.press(e: any): boolean
		glide.cancel()
		if not held:peek() or not view:peek() then
			return false
		end
		zdrag = { x = e.local_x, y = e.local_y, alt = e.alt == true, moved = false }
		tool:set({ x = e.local_x, y = e.local_y, alt = e.alt == true })
		return true
	end
	function cam.move(e: any): boolean
		local d = zdrag
		if d then
			if math.abs(e.local_x - d.x) + math.abs(e.local_y - d.y) > CamMath.REGION_SLOP then
				d.moved = true
			end
			local r = if d.moved
				then { math.min(d.x, e.local_x), math.min(d.y, e.local_y), math.abs(e.local_x - d.x), math.abs(e.local_y - d.y) }
				else nil
			tool:set({ x = e.local_x, y = e.local_y, alt = d.alt, rect = r })
			return true
		end
		if held:peek() then
			local alt = ui.modifiers and ui.modifiers.alt and ui.modifiers.alt:peek() or false
			tool:set({ x = e.local_x, y = e.local_y, alt = alt })
			return true
		end
		return false
	end
	function cam.release(e: any): boolean
		local d = zdrag
		if not d then
			return false
		end
		zdrag = nil
		local v = view:peek()
		local t = tool:peek()
		tool:set(if held:peek() and t then { x = t.x, y = t.y, alt = t.alt } else nil)
		if not v then
			return true
		end
		if d.moved and t and t.rect and t.rect[3] > CamMath.REGION_SLOP and t.rect[4] > CamMath.REGION_SLOP then
			local r = t.rect
			cam.zoom_region({ (r[1] - v.x) / v.zoom, (r[2] - v.y) / v.zoom, r[3] / v.zoom, r[4] / v.zoom })
		elseif not d.moved then
			cam.zoom_to(CamMath.step(v.zoom, if d.alt then -1 else 1), d.x, d.y)
		end
		return true
	end

	-- The pixel grid: whole-point lines over the content above 400 %, as
	-- the format's (its shader darkens light pixels by 15 % and lightens dark ones,
	-- and leaves the empty canvas clear). Without a shader: a dark and a
	-- light stroke, so a line shows on white, on black and on colour alike,
	-- cut to the top-level layers' bounds (`boxes()`, Canvas rects).
	function cam.grid_layer(boxes: (() -> { any })?): any
		return ui.canvas {
			id = `design-pixel-grid-{o.tab_id}`,
			w_full = true,
			h_full = true,
			absolute = true,
			left = 0,
			top = 0,
			pointer_events = "none",
			draw = function(c: any, w: number, h: number)
				local v = view:get()
				if not v or not Prefs.get("pixel_grid") then
					return
				end
				local a = CamMath.grid_alpha(v.zoom)
				if a <= 0 then
					return
				end
				local seg = CamMath.grid_segments(v, w, h, if boxes then boxes() else { { -1e9, -1e9, 2e9, 2e9 } })
				if #seg == 0 then
					return
				end
				local p = ui.path()
				for i = 1, #seg, 4 do
					p = p:move(seg[i], seg[i + 1]):line(seg[i + 2], seg[i + 3])
				end
				local alpha = string.format("%02x", math.floor(M.GRID_ALPHA * a * 255 + 0.5))
				c:stroke(p, "#ffffff" .. alpha, 1)
				c:stroke(p, "#000000" .. alpha, 1)
			end,
		}
	end

	-- The zoom tool's magnifier at the pointer and its region rectangle.
	function cam.tool_layer(): any
		return ui.canvas {
			id = `design-zoom-tool-{o.tab_id}`,
			w_full = true,
			h_full = true,
			absolute = true,
			left = 0,
			top = 0,
			pointer_events = "none",
			draw = function(c: any, _w: number, _h: number)
				local t = tool:get()
				if not t or not (held:get() or t.rect) then
					return
				end
				local L = o.look()
				if t.rect then
					local r = t.rect
					local x, y = math.floor(r[1]) + 0.5, math.floor(r[2]) + 0.5
					c:rect(x, y, r[3], r[4], L.marquee)
					c:stroke(ui.path():rect(x, y, math.floor(r[3] + 0.5), math.floor(r[4] + 0.5)), L.accent, 1)
				end
				-- A lens with + (in) or - (out), beside the pointer.
				local cx, cy = t.x + 16, t.y + 16
				c:rect(cx - 9, cy - 9, 18, 18, L.board .. "e6", 9)
				c:stroke(ui.path():ellipse(cx - 6, cy - 6, 12, 12), L.accent, 1.5)
				c:line(cx + 4.5, cy + 4.5, cx + 8, cy + 8, L.accent, 2)
				c:line(cx - 3, cy, cx + 3, cy, L.accent, 1.5)
				if not t.alt then
					c:line(cx, cy - 3, cx, cy + 3, L.accent, 1.5)
				end
			end,
		}
	end

	-- For the pages lane, the palette and tests (reports/04.md, camera contract).
	cam.api = {
		get = function(): any
			local v = view:peek()
			return if v then { x = v.x, y = v.y, zoom = v.zoom } else nil
		end,
		-- set({x, y, zoom}, {animate?}): cancels any motion first.
		set = function(c: any, opts: any?)
			if type(c) ~= "table" or type(c.x) ~= "number" or type(c.y) ~= "number" or type(c.zoom) ~= "number" then
				error("camera.set takes { x, y, zoom }", 2)
			end
			if c.x ~= c.x or c.y ~= c.y or c.zoom ~= c.zoom or c.zoom <= 0 then
				error("camera.set: not a finite view", 2)
			end
			cam.cancel()
			if opts and opts.animate then
				cam.go(c.x, c.y, c.zoom, true)
			else
				o.present(c.x, c.y, math.clamp(c.zoom, o.lo, o.hi))
			end
		end,
		cancel = cam.cancel,
		zoom_to = cam.zoom_to,
		zoom_region = cam.zoom_region,
		step = function(dir: number, ax: number?, ay: number?)
			local v = view:peek()
			if v then
				cam.zoom_to(CamMath.step(v.zoom, dir), ax, ay)
			end
		end,
		gliding = cam.gliding,
		zooming = cam.zooming,
		fling = cam.fling,
		sample = cam.sample,
		begin = cam.begin,
	}
	return cam
end

-- The shell's zoom menu, under 50 / 100 / 200 %: the canvas toggles, as
-- one node (so rows other lanes append keep their place).
function M.zoom_menu_rows(L: any): any
	local Kit = require("./kit")
	local rows: any = { id = "zoom-menu-canvas", w_full = true, gap = 1, ui.div { w_full = true, py = 3, px = 4, ui.div { w_full = true, h = 1, bg = L.border } } }
	for _, row in {
		{ "pixel_grid", "Shift '" },
		{ "snap_pixels", "Ctrl Shift '" },
		{ "snap_objects", nil },
	} do
		local key = row[1]
		table.insert(rows, ui.component(function(): any
			return Kit.menu_item(L, {
				label = Prefs.LABELS[key],
				shortcut = row[2],
				checked = Prefs.get(key) == true,
				on_click = function()
					M.toggle(key)
				end,
			})
		end)({}))
	end
	return ui.column(rows)
end

return M
