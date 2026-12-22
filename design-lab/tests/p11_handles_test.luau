--!nonstrict
-- Lane 11: the board's gradient and mesh handles (overlay/tab/paint_handles.luau)
-- and the typed paint clipboard (overlay/tab/paint_clipboard.luau), with a
-- stand-in for zgx's ui. Run: luau tests/p11_handles_test.luau
local H = require("../overlay/tab/paint_handles")
local Clip = require("../overlay/tab/paint_clipboard")
local Mesh = require("../overlay/tab/mesh_paint")

local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end
local function near(a: number, b: number, eps: number?): boolean
	return math.abs(a - b) <= (eps or 1e-3)
end

-- A stand-in ui: named states, timers run by hand, paths and a canvas that record.
local timers = {}
local states = {}
local fake = {
	state = function(name: string, init: any)
		if not states[name] then
			local v = init
			states[name] = {
				get = function(_)
					return v
				end,
				peek = function(_)
					return v
				end,
				set = function(_, x)
					v = x
				end,
			}
		end
		return states[name]
	end,
	after = function(_ms: number, f: () -> ())
		table.insert(timers, f)
	end,
	path = function()
		local p = { ops = {} }
		local function rec(name)
			return function(self, ...)
				table.insert(self.ops, { name, ... })
				return self
			end
		end
		p.move, p.line, p.cubic, p.close = rec("move"), rec("line"), rec("cubic"), rec("close")
		return p
	end,
	linear = function(...)
		return { "linear", ... }
	end,
}
local function run_timers()
	local t = timers
	timers = {}
	for _, f in t do
		f()
	end
end
H.use_ui(fake)
Clip.use_ui(fake)

local function canvas()
	local calls = {}
	local c = {}
	for _, name in { "circle", "line", "rect", "stroke", "fill" } do
		c[name] = function(_, ...)
			table.insert(calls, { name, ... })
		end
	end
	return c, calls
end

-- Geometry -------------------------------------------------------------------------------
do
	local g = { type = "gradient", gradientType = "linear", rotation = 0, center = { x = 0.5, y = 0.5 }, size = { width = 1, height = 1 }, colors = { { color = "#000000", position = 0 }, { color = "#FFFFFF", position = 1 } } }
	local f = H.frame(g)
	check(near(f.p0x, 0.5) and near(f.p0y, 1) and near(f.p1x, 0.5) and near(f.p1y, 0), "linear at 0 runs bottom to top")
	local g2 = H.drag_gradient(g, f, "p1", 1, 0.5)
	local f2 = H.frame(g2)
	check(near(f2.p0x, 0.5) and near(f2.p0y, 1), "dragging the end keeps the start")
	check(near(f2.p1x, 1) and near(f2.p1y, 0.5), "the end goes where it's dragged")
	check(near(g2.rotation, -45) and near(g2.center.x, 0.75) and near(g2.size.height, math.sqrt(0.125) * 2), "rotation, centre and length follow")
	local g3 = H.drag_gradient(g, f, "p0", 0, 0)
	local f3 = H.frame(g3)
	check(near(f3.p0x, 0) and near(f3.p0y, 0) and near(f3.p1x, 0.5) and near(f3.p1y, 0), "dragging the start keeps the end")

	local r = { type = "gradient", gradientType = "radial", rotation = 0, center = { x = 0.5, y = 0.5 }, size = { width = 0.6, height = 1 }, colors = g.colors }
	local fr = H.frame(r)
	check(near(fr.ex, 0.5) and near(fr.ey, 0) and near(fr.lx, 0.8), "radial: radius end up, ellipse end right")
	local r2 = H.drag_gradient(r, fr, "center", 0.5, 0.25)
	local fr2 = H.frame(r2)
	check(near(fr2.cx, 0.5) and near(fr2.cy, 0.25) and near(fr2.ex, 0.5) and near(fr2.ey, 0), "moving the centre keeps the radius end")
	check(near(r2.size.width, 0.3), "and keeps the ellipse's proportion")
	local r3 = H.drag_gradient(r, fr, "radius", 1, 0.5)
	check(near(r3.rotation, -90) and near(r3.size.height, 1), "the radius end turns and sizes")
	local r4 = H.drag_gradient(r, fr, "ellipse", 0.1, 0.5)
	check(near(r4.size.width, 0.8) and near(r4.size.height, 1), "the ellipse end sizes the other axis")

	local a = { type = "gradient", gradientType = "angular", rotation = 30, center = { x = 0.4, y = 0.6 }, size = { width = 0.5, height = 0.8 }, colors = g.colors }
	local fa = H.frame(a)
	for _, t in { 0, 0.2, 0.55, 0.9 } do
		local x, y = H.stop_at(fa, t)
		check(near(H.t_at(fa, x, y, 300, 200), t), `angular stop {t} round trip`)
	end
	local x, y = H.stop_at(f, 0.25)
	check(near(H.t_at(f, x, y, 100, 100), 0.25) and near(H.t_at(f, 0.5, 2, 100, 100), 0), "linear stops project and clamp")

	local m = H.move_stop({ type = "gradient", colors = { "#FF0000", "#00FF00", "#0000FF" } }, 2, 0.7)
	check(m.colors[2].position == 0.7 and m.colors[1].position == 0 and m.colors[3].position == 1 and m.colors[1].color == "#FF0000", "moving a stop writes positions for plain colours")
	local added, i = H.add_stop(g, 0.5, "#808080FF")
	check(#added.colors == 3 and i == 3 and added.colors[3].position == 0.5, "a stop is added")
	check(H.remove_stop(g, 1) == nil, "two stops stay")
	check(#(H.remove_stop(added, 3) :: any).colors == 2, "a third goes")
	check(H.color_at(H.stops(g), 0.5) == "#808080FF", "colour half way")
	check(H.color_at(H.stops(g), 0) == "#000000FF" and H.color_at(H.stops(g), 1) == "#FFFFFFFF", "colour at the ends")
	check(H.kind({ type = "mesh_gradient" }) == "mesh" and H.kind("#fff") == nil and H.kind({ type = "image" }) == nil, "kinds")
end

-- A session on a layer: presses, drags, live commits, keys -------------------------------
local IX = { by = { a = { m = { a = 1, b = 0, c = 0, d = 1, e = 100, f = 50 }, it = { box = { w = 200, h = 100 } } } } }
local V = { x = 10, y = 20, zoom = 2 }
local function screen(u, w)
	return H.to_screen({ m = IX.by.a.m, w = 200, h = 100 }, V, u, w)
end
do
	local sx, sy = screen(0.5, 0.5)
	check(sx == 410 and sy == 220, "box fractions to screen points")
	local u, w = H.from_screen({ m = IX.by.a.m, w = 200, h = 100 }, V, sx, sy)
	check(near(u, 0.5) and near(w, 0.5), "and back")

	local commits = {}
	local paint = { type = "gradient", gradientType = "linear", rotation = 0, colors = { { color = "#000000", position = 0 }, { color = "#FFFFFF", position = 1 } } }
	local function commit(np, live)
		table.insert(commits, { p = np, live = live })
		paint = np
	end
	local id = function(v)
		return v
	end
	check(not H.active(), "no session at first")
	local tk0 = H.open({ ids = { "a", "b" }, slot = "paint-fill-1" }, paint, id, commit)
	check(not H.active(), "two layers: no handles")
	H.close(tk0)
	check(not H.active() and not H.press(IX, V, 0, 0, false), "nothing taken without a session")
	H.open({ ids = { "a" }, slot = "paint-fill-1" }, "#FF0000", id, commit)
	check(not H.active(), "a solid paint: no handles")
	local tk = H.open({ ids = { "a" }, slot = "paint-fill-1" }, paint, id, commit)
	check(H.active(), "a gradient on one layer: handles")

	-- the end handle (top middle)
	local ex, ey = screen(0.5, 0)
	check(H.hit(IX, V, ex + 3, ey + 2).what == "p1", "the end handle is hit within its radius")
	check(H.hover(IX, V, ex, ey) == "grab", "a grab cursor over it")
	check(H.hover(IX, V, 15, 25) == nil, "none away from the handles")
	check(H.press(IX, V, ex, ey, false), "a press on it is taken")
	local tx, ty = screen(0.97, 0.52)
	H.move(IX, V, tx, ty, false)
	check(#commits == 1 and commits[1].live == true, "the first move commits at once, live")
	local tx2, ty2 = screen(1.015, 0.51)
	H.move(IX, V, tx2, ty2, false)
	check(#commits == 1, "the next waits for its moment")
	run_timers()
	check(#commits == 2 and commits[2].live == true, "then goes, live (one undo step)")
	local f = H.frame(commits[2].p)
	check(near(f.p1x, 1) and near(f.p1y, 0.5), "snapped to the box's edge middle")
	H.move(IX, V, tx, ty, true)
	H.release()
	local last = commits[#commits].p
	check(near(H.frame(last).p1x, 0.97) and near(H.frame(last).p1y, 0.52), "Ctrl: no snapping; release sends the last place")
	run_timers()

	-- the picker builds again with the committed paint
	H.open({ ids = { "a" }, slot = "paint-fill-1" }, paint, id, commit)
	-- a click on the line adds a stop there, with the colour there
	local fl = H.frame(paint)
	local lx, ly = H.stop_at(fl, 0.5)
	local mx, my = screen(lx, ly)
	local n0 = #commits
	check(H.hit(IX, V, mx, my).what == "line", "the line is hit between stops")
	check(H.press(IX, V, mx, my, false), "a press on the line is taken")
	H.release()
	run_timers()
	check(#commits > n0 and #paint.colors == 3, "a stop is added on the line")
	check(paint.colors[3].color == "#808080FF" and near(paint.colors[3].position, 0.5, 0.01), "with the colour half way")
	check(H.selected_stop() == 3, "and picked")
	H.open({ ids = { "a" }, slot = "paint-fill-1" }, paint, id, commit)
	check(H.key({ key = "Delete" }) and #paint.colors == 2 and commits[#commits].live == false, "Delete removes the picked stop (one step)")
	check(not H.key({ key = "Delete" }), "Delete with no stop picked is left to the canvas")
	check(not H.key({ key = "Delete", editing = true }), "typing is left alone")

	-- a stop marker drags along the line
	H.open({ ids = { "a" }, slot = "paint-fill-1" }, paint, id, commit)
	local found
	do
		local f2 = H.frame(paint)
		local ax, ay = H.stop_at(f2, 0)
		local px, py = screen(ax, ay)
		for k = 0, 31 do
			local a = k / 32 * math.pi * 2
			local qx, qy = px + math.cos(a) * 16, py + math.sin(a) * 16
			local h = H.hit(IX, V, qx, qy)
			if not found and h and h.what == "stop" and h.i == 1 then
				found = { x = qx, y = qy }
			end
		end
	end
	check(found ~= nil, "a stop's marker sits beside the line")
	if found then
		H.press(IX, V, found.x, found.y, false)
		local f2 = H.frame(paint)
		local ax, ay = H.stop_at(f2, 0.3)
		local px, py = screen(ax, ay)
		H.move(IX, V, px, py, false)
		H.release()
		run_timers()
		check(near(paint.colors[1].position, 0.3, 0.01), "dragging the marker moves the stop")
	end

	-- drawing
	local c, calls = canvas()
	H.draw(c, IX, V, { accent = "#0D99FF" })
	local kinds = {}
	for _, call in calls do
		kinds[call[1]] = (kinds[call[1]] or 0) + 1
	end
	check((kinds.circle or 0) >= 4 and (kinds.rect or 0) >= 6 and (kinds.line or 0) >= 2, "handles, stops and the line are drawn")
	H.close(tk)
	check(H.active(), "an older picker's close leaves the newer session")
	local tkr = H.open({ ids = { "a" }, slot = "paint-fill-1" }, { type = "gradient", gradientType = "radial", colors = paint.colors }, id, commit)
	local c2, calls2 = canvas()
	H.draw(c2, IX, V, nil)
	local strokes = 0
	for _, call in calls2 do
		if call[1] == "stroke" then
			strokes += 1
		end
	end
	check(strokes == 2, "a radial gradient's ellipse is drawn")
	H.close(tkr)
	check(not H.active(), "closing the picker ends the session")
end

-- Mesh points and handles ------------------------------------------------------------------
do
	local commits = {}
	local paint = Mesh.to_paint(Mesh.default(3, 3))
	local function commit(np, live)
		table.insert(commits, { p = np, live = live })
		paint = np
	end
	local id = function(v)
		return v
	end
	local tk = H.open({ ids = { "a" }, slot = "paint-fill-1" }, paint, id, commit)
	H.set_points({})
	local cx, cy = screen(0.5, 0.5)
	check(H.hit(IX, V, cx + 2, cy).what == "point", "a mesh point is hit")
	check(H.press(IX, V, cx, cy, false), "a press on it is taken")
	check(H.points()[5] == true, "and selects it")
	local tx, ty = screen(0.51, 0.49)
	H.move(IX, V, tx, ty, false)
	H.release()
	run_timers()
	local m = Mesh.normalize(paint)
	check(m and near(m.points[5].pos[1], 0.5) and near(m.points[5].pos[2], 0.5) and #commits == 0, "a small move snaps back to the middle (nothing to change)")
	H.open({ ids = { "a" }, slot = "paint-fill-1" }, paint, id, commit)
	H.press(IX, V, cx, cy, false)
	local t2x, t2y = screen(0.6, 0.4)
	H.move(IX, V, t2x, t2y, false)
	H.release()
	run_timers()
	m = Mesh.normalize(paint)
	check(m and near(m.points[5].pos[1], 0.6) and near(m.points[5].pos[2], 0.4), "a point drags")
	check(paint.points[5].position ~= nil or paint.points[5][1] ~= nil, "written in the format's form")

	-- its handles show; the right one drags, mirrored
	H.open({ ids = { "a" }, slot = "paint-fill-1" }, paint, id, commit)
	local hx = 0.25 / 2
	local rx, ry = screen(0.6 + hx, 0.4)
	check(H.hit(IX, V, rx, ry).what == "cp", "the selected point's handle is hit")
	H.press(IX, V, rx, ry, false)
	local nx, ny = screen(0.6 + hx, 0.3)
	H.move(IX, V, nx, ny, false)
	H.release()
	run_timers()
	m = Mesh.normalize(paint)
	check(m and near(m.points[5].r[1], hx) and near(m.points[5].r[2], -0.1) and near(m.points[5].l[1], -hx) and near(m.points[5].l[2], 0.1), "mirrored: the opposite handle turns too")
	H.set_mirrored(false)
	H.open({ ids = { "a" }, slot = "paint-fill-1" }, paint, id, commit)
	local r2x, r2y = screen(0.6 + hx, 0.3)
	H.press(IX, V, r2x, r2y, false)
	local n2x, n2y = screen(0.6 + hx, 0.5)
	H.move(IX, V, n2x, n2y, false)
	H.release()
	run_timers()
	m = Mesh.normalize(paint)
	check(m and near(m.points[5].r[2], 0.1) and near(m.points[5].l[2], 0.1), "independent: only that handle")
	H.set_mirrored(true)

	-- Shift adds a point; a press on nothing clears; Escape clears
	H.open({ ids = { "a" }, slot = "paint-fill-1" }, paint, id, commit)
	local p1x, p1y = screen(0, 0)
	H.press(IX, V, p1x, p1y, true)
	H.release()
	check(H.points()[1] and H.points()[5], "Shift adds a point")
	H.press(IX, V, p1x, p1y, true)
	H.release()
	check(not H.points()[1] and H.points()[5], "Shift on a selected one takes it away")
	check(H.press(IX, V, 300, 600, false) and next(H.points()) == nil, "a press on nothing clears the points")
	check(not H.press(IX, V, 300, 600, false), "and with none, the press is the canvas's")
	H.set_points({ [2] = true })
	check(H.key({ key = "Escape" }) and next(H.points()) == nil, "Escape clears them")

	local c, calls = canvas()
	H.set_points({ [5] = true })
	H.draw(c, IX, V, { accent = "#0D99FF" })
	local kinds = {}
	for _, call in calls do
		kinds[call[1]] = (kinds[call[1]] or 0) + 1
	end
	check((kinds.stroke or 0) == 2, "the outline is drawn")
	check((kinds.circle or 0) >= 9 * 2 + 4 * 2, "points and the selected one's handles are drawn")
	H.set_outline(false)
	local c2, calls2 = canvas()
	H.draw(c2, IX, V, nil)
	local s2 = 0
	for _, call in calls2 do
		if call[1] == "stroke" then
			s2 += 1
		end
	end
	check(s2 == 0, "outline off")
	H.set_outline(true)
	H.close(tk)
end

-- The paint clipboard ----------------------------------------------------------------------
do
	local tokens = {
		brand = { type = "color", value = "#3355FF" },
		themed = { type = "color", value = { { value = "#111111", theme = { mode = "dark" } }, { value = "#EEEEEE" } } },
		alias = { type = "color", value = "$brand" },
		gap = { type = "number", value = 8 },
	}
	local node = {
		type = "rectangle",
		fill = { "$brand", { type = "gradient", gradientType = "linear", colors = { { color = "$alias", position = 0 }, { color = "#FFFFFF", position = 1 } } } },
		stroke = { fill = "$themed", thickness = 3, align = "center" },
		effect = { { type = "shadow", shadowType = "outer", offset = { x = 0, y = 4 }, blur = 12, spread = 0, color = "#00000026" } },
	}
	check(Clip.capture("fill", { type = "rectangle" }, tokens) == nil, "nothing to copy: no clip")
	local c = Clip.capture("all", node, tokens, "d1") :: any
	check(c and #c.fill == 2 and c.stroke.thickness == 3 and #c.effect == 1, "all three copied")
	check(c.refs.brand.value == "#3355FF" and c.refs.alias.value == "#3355FF" and c.refs.themed.value == "#111111", "variables noted with their values")
	node.fill[1] = "#000000"
	check(c.fill[1] == "$brand", "a copy, not the layer's tables")
	Clip.set(c)
	check(Clip.held() == c and Clip.watch() == c, "held in the window state")
	check(Clip.describe(c) == "2 fills, stroke, 1 effect", "described")

	-- into a Design with brand (same kind) but not themed or alias
	local other = { brand = { type = "color", value = "#000000" }, alias = { type = "number", value = 3 } }
	local target = { type = "frame", fill = "#FFFFFF", stroke = { fill = "#000000", thickness = 1, align = "inside" } }
	local props, replaced = Clip.paste_props(c, target, other)
	check(props and #props.fill == 3 and props.fill[1] == "#FFFFFF" and props.fill[2] == "$brand", "fills added after the layer's own; a variable it has stays")
	check(props.fill[3].colors[1].color == "#3355FF", "a variable of another kind becomes its value")
	check(props.stroke.fill == "#111111" and props.stroke.thickness == 1 and props.stroke.align == "inside", "stroke paints replaced, weight kept")
	check(#props.effect == 1 and props.effect[1].blur == 12, "effects added")
	check(replaced == 2, "two variables replaced")
	local p2 = Clip.paste_props(c, { type = "text", fill = "#000000" }, other)
	check(p2 and p2.stroke == nil and #p2.fill == 3, "no stroke onto text")
	local p3 = Clip.paste_props(Clip.only(c, "stroke"), { type = "frame" }, other)
	check(p3 and p3.stroke.thickness == 3 and p3.fill == nil and p3.effect == nil, "only the stroke: weight from the copy when the layer had none")
	check(Clip.has(c, "fill") and Clip.has(c, "effect") and Clip.has(c, "paint") and not Clip.has(nil, "all"), "has")
	local one = Clip.capture_paint({ type = "gradient", colors = { { color = "$brand", position = 0 } } }, tokens)
	check(one and one.kind == "paint" and one.refs.brand.value == "#3355FF", "one paint copied")
	check(Clip.one_paint(one, {}).colors[1].color == "#3355FF", "pasted where the variable is missing: its value")
	check(Clip.one_paint(c, tokens) == "$brand", "the first fill stands for one paint")
	local fx = Clip.paste_props(Clip.only(c, "effect"), { type = "frame", effect = { type = "blur", radius = 4 } }, {})
	check(fx and #fx.effect == 2 and fx.effect[1].type == "blur", "an effect stack written alone is kept first")
	check(Clip.list_of("__null")[1] == nil and Clip.pack({}) == "__null" and Clip.pack({ "#fff" }) == "#fff", "lists")
end

print(`lane 11 handles and clipboard: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures")
end
