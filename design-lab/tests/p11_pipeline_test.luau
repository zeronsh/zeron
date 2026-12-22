--!nonstrict
-- Lane 11 on an assembled plugin (design-lab/build/design-lab, after the
-- parity loader with --only 01,11): a file mesh gradient imports as a mesh,
-- exports unchanged, reaches the scene as a mesh paint, draws as triangles
-- (a cached native bitmap on the board), and exports to HTML as an embedded
-- PNG. Older imports (linear stand-in + stash) draw as meshes.
local L = require("./file_format/lib")
local DesignFile, J, U = L.DesignFile, L.J, L.U
local Scene = L.Scene
local check = L.check
local B = "../build/design-lab/"
local LANE12 = (...) == "lane12" -- run with -a lane12 on a copy with lanes 11 and 12

local MESH = {
	type = "mesh_gradient", columns = 3, rows = 2, opacity = 0.5,
	colors = { "#FF0000", "#00FF00", "#0000FF", "#FFFFFF", "$brand", "#000000" },
	points = { { 0, 0 }, { 0.5, 0 }, { 1, 0 }, { 0, 1 }, { position = { 0.5, 0.8 }, topHandle = { 0, -0.5 } }, { 1, 1 } },
}
local DOC = {
	version = "2.26",
	variables = { brand = { type = "color", value = "#8800FF" } },
	children = {
		{ type = "frame", id = "f", name = "Screen", width = 200, height = 100, layout = "none", children = {
			{ type = "rectangle", id = "r", width = 120, height = 60, cornerRadius = 8, fill = U.deep_copy(MESH) },
			{ type = "ellipse", id = "e", x = 130, width = 60, height = 60, fill = { "#222222", U.deep_copy(MESH) } },
		} },
	},
}

local d, warns = DesignFile.fromDesignFile(U.deep_copy(DOC))
check(d ~= nil, "imports")
local r, e
L.walk(d.children, function(n)
	if n.id == "r" then r = n elseif n.id == "e" then e = n end
end)
check(r and r.fill.type == "mesh_gradient" and r.fill.columns == 3 and r.fill.points[5].topHandle[2] == -0.5, "mesh kept as the reference editor wrote it")
check(e and e.fill[2].type == "mesh_gradient", "mesh in a stack")
for _, w in warns do
	check(not string.find(w, "mesh", 1, true), "no mesh approximation warning: " .. w)
end
local back = DesignFile.toDesignFile(L.stored(d))
local br
L.walk(back.children, function(n)
	if n.id == "r" then br = n end
end)
check(br and U.equal(br.fill, MESH), "export writes the mesh back unchanged: " .. table.concat(L.diff(br and br.fill, MESH), "; "))

-- an edited mesh round-trips too (points re-compacted)
local Mesh = require(B .. "tab/mesh_paint")
local m = assert(Mesh.normalize(r.fill))
local edited = Mesh.to_paint(Mesh.move_handle(m, 2, Mesh.BOTTOM, 0.6, 0.4, true), r.fill)
r.fill = edited
local back2 = DesignFile.toDesignFile(L.stored(d))
L.walk(back2.children, function(n)
	if n.id == "r" then br = n end
end)
check(br.fill.points[2].bottomHandle and br.fill.points[2].topHandle and math.abs(br.fill.points[2].topHandle[1] + 0.1) < 1e-9, "edited handles exported (mirrored)")
check(br.fill.opacity == 0.5, "opacity kept")
r.fill = U.deep_copy(MESH)

-- scene: resolved tokens, mesh paint with a stand-in
local Resolve, Layout = L.Resolve, L.Layout
local res = Resolve.new(d, {})
local roots = res:roots(d)
Layout.run(roots)
local items = Scene.items(roots[1], { icons = function() return nil end })
local ri, ei
for _, it in items do
	if it.id == "r" then ri = it elseif it.id == "e" then ei = it end
end
local mp = ri and ri.fill and ri.fill[1]
check(mp and mp.k == "mesh" and mp.op == 0.5, "scene mesh paint with opacity")
check(mp and mp.colors[5][1] == 0x88 and mp.colors[5][3] == 0xFF, "token resolved in a mesh colour")
check(mp and string.match(mp.mkey, "^mesh:%x+$") ~= nil and mp.stand.k == "linear" and #mp.stops >= 2, "key and stand-in")
check(ei and #ei.fill == 2 and ei.fill[2].k == "mesh", "stack order kept")

-- an older import's linear stand-in with its stashed mesh draws the mesh;
-- once the gradient was edited, it stays the edited gradient
local stash = { type = "gradient", gradientType = "linear", rotation = 225,
	colors = { { color = "#FF0000", position = 0 }, { color = "#000000", position = 1 } } }
stash[DesignFile.STASH] = { mesh = U.deep_copy(MESH), as = U.deep_copy(stash.colors) }
local old = Scene.paints({ stash })
check(old and old[1].k == "mesh", "stashed mesh drawn")
local changed = U.deep_copy(stash)
changed.colors[1].color = "#00FFFF"
local ch = Scene.paints({ changed })
check(ch and ch[1].k == "linear", "edited stand-in stays a gradient")

-- a mesh beside an image fill: the image record is left as the scene makes it
-- (with lane 12 applied: its crop and the stored picture's size kept)
do
	local imgs = { ["p.png"] = "img:k1", ["\0size\0p.png"] = "640x480" }
	local mixed = Scene.paints({ MESH, { type = "image", url = "p.png", mode = "fill", transform = { 2, 0, 0, 1, -1, 0 } } }, imgs)
	check(mixed and mixed[1].k == "mesh" and mixed[2].k == "image" and mixed[2].src == "img:k1", "mesh and image side by side")
	if LANE12 then
		check(mixed[2].iw == 640 and mixed[2].ih == 480 and type(mixed[2].crop.w) == "number", "lane 12's crop, iw and ih kept next to a mesh")
	end
end

-- drawing (tests/p11_draw_test.luau has the detail): a final picture is the
-- mesh's triangles at once, clipped to the outline, never the stand-in; the
-- board gets one native bitmap per mesh, size and zoom
local MeshDraw = require(B .. "tab/mesh_draw")
local calls = {}
local canvas = setmetatable({}, { __index = function(_, k)
	if k == "features" then
		return nil -- (the baseline host: no native layers)
	end
	return function(_, ...)
		table.insert(calls, { k, ... })
	end
end })
local path_obj = {}
function path_obj.move(self) return self end
path_obj.line, path_obj.close, path_obj.cubic = path_obj.move, path_obj.move, path_obj.move
local jobs = {}
MeshDraw.use_ui({
	path = function() return path_obj end,
	linear = function(...) return { "linear", ... } end,
	render_canvas = function(draw, o)
		local job = { draw = draw, o = o }
		table.insert(jobs, job)
		return { after = function(_, ok) job.ok = ok end }
	end,
	decode_image = function(b64)
		return { after = function(_, ok) ok({ bitmap = b64 }) end }
	end,
})
local function bounds(it, mm)
	return mm.e, mm.f, it.box.w, it.box.h
end
local ident = { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }
MeshDraw.forget()
check(MeshDraw.fill(canvas, ri, ident, 1, mp, function() return "PATH" end, bounds), "final: drawn")
local fills = 0
local images = 0
for _, c in calls do
	if c[1] == "fill" then fills += 1 elseif c[1] == "image" then images += 1 end
end
check(images == 0, "final: no bitmap")
check(calls[1][1] == "clip" and calls[#calls][1] == "restore" and fills > 1000, `final: clip, {fills} triangle fills, restore`)
check(#jobs == 0, "final: nothing made off the main thread")
table.clear(calls)
MeshDraw.on_board = function() return true end
check(MeshDraw.fill(canvas, ri, ident, 1, mp, function() return "PATH" end, bounds), "board: drawn while its bitmap is made")
check(#jobs == 1 and jobs[1].o.width == 120 and jobs[1].o.scale == 2, "board: one bitmap asked at the zoom")
local told = {}
MeshDraw.notify = function(k) table.insert(told, k) end
jobs[1].ok("PNG")
check(told[1] == mp.mkey, "arrival tells the board with the mesh key")
table.clear(calls)
MeshDraw.fill(canvas, ri, ident, 1, mp, function() return "PATH" end, bounds)
check(#calls == 1 and calls[1][1] == "image" and calls[1][7].opacity == 0.5, "board: the bitmap, faded")
MeshDraw.on_board = function() return false end
MeshDraw.notify = nil
MeshDraw.forget()

-- HTML export embeds the mesh as a PNG layer over the solid
local Export = require(B .. "engine/export")
local html = Export.html(L.stored(d), nil, { scaffold = true })
check(string.find(html, "data:image/png;base64,iVBORw0K", 1, true) ~= nil, "HTML export embeds the mesh")
check(string.find(html, "#222222", 1, true) ~= nil or string.find(html, "34, 34, 34", 1, true) ~= nil or string.find(html, "#222", 1, true) ~= nil, "the solid under it stays")

L.done("lane 11 pipeline")
