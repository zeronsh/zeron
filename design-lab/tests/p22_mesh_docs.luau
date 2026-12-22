--!nonstrict
-- Lane 22: synthetic documents with mesh gradient fills, shared by
-- tests/vx_mesh_driver.luau (with `buffer`) and tests/p22_mesh_nobuf_driver.luau
-- (a copy where every module has no `buffer`, as on the service).
local M = {}

-- a 3 x 3 mesh, its middle point moved and its handles turned (curved patches)
local function curved(): any
	return {
		type = "mesh_gradient", columns = 3, rows = 3,
		colors = { "#FF3B30", "#FFCC00", "#34C759", "#AF52DE", "#FFFFFF", "#007AFF", "#000000", "#FF9500", "#5AC8FA" },
		points = {
			{ 0, 0 }, { 0.5, 0 }, { 1, 0 },
			{ 0, 0.5 }, { position = { 0.62, 0.38 }, leftHandle = { -0.2, 0.08 }, rightHandle = { 0.2, -0.08 }, topHandle = { 0.05, -0.15 }, bottomHandle = { -0.05, 0.15 } }, { 1, 0.5 },
			{ 0, 1 }, { 0.5, 1 }, { 1, 1 },
		},
	}
end
M.curved = curved

-- translucent corners (the alpha differs across the mesh: PDF needs a mask)
function M.translucent(): any
	return { type = "mesh_gradient", columns = 2, rows = 2, colors = { "#FF000080", "#00FF00FF", "#0000FFFF", "#FFFF0020" }, points = {} }
end

-- opaque corners at half the paint's opacity: alpha 128 once, never 64
function M.half(): any
	return { type = "mesh_gradient", columns = 2, rows = 2, opacity = 0.5, colors = { "#FF0000", "#00FF00", "#0000FF", "#FFFF00" }, points = {} }
end

local function frame(id: string, name: string, x: number, w: number, h: number, children: { any }): any
	return { type = "frame", id = id, name = name, page = "p1", x = x, y = 0, width = w, height = h, fill = "#FFFFFF", children = children }
end

-- "mx": a turned, rounded, curved mesh; translucent; half opacity
function M.mx(with_mesh: boolean?): any
	local on = with_mesh ~= false
	return {
		version = "2.0", pages = { { id = "p1", name = "Mesh" } },
		children = {
			frame("MX", "Meshes", 0, 240, 300, {
				{ type = "rectangle", id = "mesh", x = 40, y = 30, width = 160, height = 100, rotation = 20, cornerRadius = 12, fill = if on then curved() else nil },
				{ type = "rectangle", id = "amesh", x = 20, y = 160, width = 100, height = 60, fill = if on then M.translucent() else nil },
				{ type = "rectangle", id = "hmesh", x = 130, y = 160, width = 100, height = 60, fill = if on then M.half() else nil },
			}),
		},
	}
end

-- "many": two frames of n meshes each, every mesh its own colours
function M.many(n: number): any
	local frames = {}
	for f = 1, 2 do
		local kids = {}
		for i = 1, n do
			local m = curved()
			m.colors[5] = string.format("#%02X%02X%02X", (i * 37 + f * 11) % 256, (i * 73) % 256, (f * 97 + i) % 256)
			table.insert(kids, { type = "rectangle", id = `m{f}_{i}`, x = ((i - 1) % 5) * 130, y = ((i - 1) // 5) * 130, width = 120, height = 120, fill = m })
		end
		table.insert(frames, frame(`F{f}`, `Many {f}`, (f - 1) * 700, 650, 130 * math.ceil(n / 5), kids))
	end
	return { version = "2.0", pages = { { id = "p1", name = "Many" } }, children = frames }
end

-- 6 x 6 black and white (steep everywhere): lane 11 draws it at full scale
function M.checker(): any
	local colors = {}
	for i = 0, 35 do
		colors[i + 1] = if (i // 6 + i % 6) % 2 == 0 then "#000000" else "#FFFFFF"
	end
	return { type = "mesh_gradient", columns = 6, rows = 6, colors = colors, points = {} }
end

-- its top edge pulled into the box: lane 11 draws an inward edge at full scale
function M.dented(): any
	local m = curved()
	m.points[2] = { 0.5, 0.25 }
	return m
end

-- one mesh, for the interleaved exports of two documents
function M.one(mesh: any): any
	return { version = "2.0", pages = { { id = "p1", name = "One" } },
		children = { frame("ONE", "One", 0, 180, 140, { { type = "rectangle", id = "m", x = 10, y = 10, width = 160, height = 120, fill = mesh } }) } }
end

return M
