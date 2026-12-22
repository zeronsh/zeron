--!strict
local SavedNames = require("./saved_names")
-- Lane 11: a mesh gradient fill as the scene carries it (engine/scene.luau
-- calls this for `mesh_gradient` paints, and for documents imported before
-- meshes were drawn, whose the file format mesh is kept beside a linear stand-in).
--
--   { k = "mesh", mesh = <normalized>, colors = { RGBA }, mkey = "mesh:<hash>",
--     stops, stand = <a linear paint for renderers without meshes>, op, blend }
local Mesh = require("../tab/mesh_paint")

local M = {}

local function same(a: any, b: any): boolean
	if type(a) ~= type(b) then
		return false
	end
	if type(a) ~= "table" then
		return a == b
	end
	for k, v in a do
		if not same(v, b[k]) then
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

-- A gradient written by an older import that still carries its untouched
-- the file format mesh (engine/design_file.luau's stash): its mesh, else nil.
function M.stashed(v: any): any?
	if type(v) ~= "table" or v.type ~= "gradient" then
		return nil
	end
	local s = v[SavedNames.KEY]
	if type(s) ~= "table" or type(s.mesh) ~= "table" or not same(v.colors, s.as) then
		return nil
	end
	return s.mesh
end

-- 32-bit FNV-1a, twice (two seeds), as hex.
function M.hash(s: string): string
	local h1, h2 = 2166136261, bit32.bxor(2166136261, 0x5bd1e995)
	for i = 1, #s do
		local c = string.byte(s, i)
		h1 = bit32.bxor(h1, c)
		h1 = (h1 * 16777619) % 4294967296
		h2 = bit32.bxor(h2, c)
		h2 = (h2 * 16777619 + 1) % 4294967296
	end
	return string.format("%08x%08x", h1, h2)
end

function M.paint(v: any, op: number?, blend: string?): any?
	local src = if v.type == "mesh_gradient" then v else M.stashed(v)
	local m = Mesh.normalize(src)
	if not m then
		return nil
	end
	local colors = Mesh.rgba(m)
	local stand = Mesh.stand_in(colors)
	local stops = {}
	for i, c in stand do
		table.insert(stops, { color = c, pos = (i - 1) / math.max(#stand - 1, 1) })
	end
	return {
		k = "mesh",
		mesh = m,
		colors = colors,
		mkey = "mesh:" .. M.hash(Mesh.key(m, colors)),
		stops = stops,
		stand = { k = "linear", stops = stops, center = { x = 0.5, y = 0.5 }, size = { w = 1, h = 1 }, rot = -90, op = op, blend = blend },
		op = op,
		blend = blend,
	}
end

-- The HTML export's mesh layers (engine/mesh_html.luau): Export.html is
-- wrapped (`wrap`), starts with `begin(opts)` (its scale and pixel budget),
-- then each layer is `css(p, box)`, a PNG sized for the box at that scale.
function M.begin(opts: any?)
	require("./mesh_html").begin(opts)
end

function M.css(p: any, box: any?): string
	return require("./mesh_html").css(p, box)
end

-- Export.html wrapped so its mesh layers are drawn between its two runs,
-- yielding (engine/mesh_html.luau `wrap`).
function M.wrap(html: any): any
	return require("./mesh_html").wrap(html)
end

return M
