--!nonstrict
-- Lane 23 probe for a copy with lanes 11, 12 and 15 (tests/p23_shader_html_test.py --lanes 11,12,15):
-- one page with a current shader still, a stale one, a turned picture crop
-- (lane 12), a mesh gradient (lane 11) and an ordinary sibling, as a page and
-- a fragment, then through the slide delivery (embedded and relative), and
-- with the mesh PNG writer failing (a host without `buffer`).
local Text = require("./text")
Text.use(function(s, o)
	return #s * (o.size or 16) * 0.55, (o.line_height or (o.size or 16) * 1.25)
end)
local Export = require("./export")
local Scene = require("./scene")
local Layout = require("./layout")
local Resolve = require("./resolve")
local DesignFile = require("./design_file")
local S = require("./lab_shader")
local H = require("./shader_html")
local MH = require("./mesh_html")
local Ext = require("./ext/p23_slides")

local passed, failed = 0, 0
local function check(name: string, fn: () -> ())
	local ok, e = pcall(fn)
	if ok then
		passed += 1
		print("ok   " .. name)
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(e))
	end
end
local function has(s, sub, what)
	assert(string.find(s, sub, 1, true), (what or "") .. ": expected " .. sub)
end
local function hasnt(s, sub, what)
	assert(not string.find(s, sub, 1, true), (what or "") .. ": unexpected " .. sub)
end
local function deep(v)
	if type(v) ~= "table" then
		return v
	end
	local c = {}
	for k, x in v do
		c[k] = deep(x)
	end
	return c
end

local SRC = "/** @content */\nuniform sampler2D u_in;\nvoid main(){ gl_FragColor = vec4(1.0); }\n"
local K = S.hash(SRC)
S._remember(K, SRC)

-- a mesh fill as lane 11's import makes it
local MESH = DesignFile.fromDesignFile({ version = "2.26", children = { { type = "frame", id = "m", width = 10, height = 10, fill = {
	type = "mesh_gradient", columns = 3, rows = 3,
	colors = { "#FF0000", "#FFD400", "#00C853", "#2962FF", "#FFFFFF", "#AA00FF", "#00E5FF", "#FF4081", "#000000" },
	points = { { 0, 0 }, { 0.5, 0 }, { 1, 0 }, { 0, 0.5 }, { position = { 0.62, 0.4 }, rightHandle = { 0.28, -0.2 } }, { 1, 0.5 }, { 0, 1 }, { 0.5, 1 }, { 1, 1 } },
} } } }).children[1].fill

local function design(stills)
	local function fxl(id)
		return { { type = "shader", url = "shaders/a.glsl", labKey = K, uniforms = {}, labStill = stills and stills[id] } }
	end
	return { children = { { id = "pg", type = "frame", name = "pg", x = 0, y = 0, width = 900, height = 500, fill = "#0f172a", children = {
		{ id = "fxok", type = "frame", name = "fxok", x = 20, y = 20, width = 200, height = 120, fill = "#38bdf8", effect = fxl("fxok"),
			children = { { id = "t1", type = "text", x = 4, y = 4, content = "OkText", fontFamily = "Inter", fontSize = 12, fill = "#ffffff" } } },
		{ id = "fxold", type = "frame", name = "fxold", x = 240, y = 20, width = 200, height = 120, fill = "#38bdf8", effect = fxl("fxold"),
			children = { { id = "t2", type = "text", x = 4, y = 4, content = "OldText", fontFamily = "Inter", fontSize = 12, fill = "#ffffff" } } },
		{ id = "crop", type = "rectangle", name = "crop", x = 20, y = 200, width = 200, height = 200,
			fill = { type = "image", url = "images/pic.png", mode = "contain", transform = { 0, 1, -1, 0, 1, 0 } } },
		{ id = "mesh", type = "rectangle", name = "mesh", x = 260, y = 200, width = 400, height = 240, fill = deep(MESH) },
		{ id = "sib", type = "rectangle", name = "sib", x = 700, y = 200, width = 100, height = 100, fill = "#22c55e" },
	} } } }
end

local live = {}
do
	local d = design(nil)
	local roots = Resolve.new(d):roots(d)
	Layout.run(roots)
	for _, it in Scene.items(roots[1], {}) do
		if it.fxo then
			live[it.fxo] = it.fill[1].live
		end
	end
end
local URL = {
	fxok = "lab:custom/" .. K .. ".aa11-" .. S.still_sig(live.fxok),
	fxold = "lab:custom/" .. K .. ".bb22-0000000000",
}
local LINKS = { [URL.fxok] = "img:aa11", [URL.fxold] = "img:bb22", ["images/pic.png"] = "img:pic" }
local SIZES = { ["\0size\0images/pic.png"] = "200x100" }
local DOC = design(URL)

local function export(opts)
	opts.layerIds, opts.shaderLinks, opts.sizes = true, LINKS, SIZES
	return Export.html(deep(DOC), nil, opts)
end

for _, m in { { "page", {} }, { "fragment", { scaffold = false } } } do
	local html
	check("mixed " .. m[1] .. ": exports", function()
		MH.forget()
		html = export(m[2])
	end)
	if not html then
		continue
	end
	check("mixed " .. m[1] .. ": the current still flattens, the stale one keeps its content", function()
		has(html, URL.fxok)
		hasnt(html, "OkText")
		has(html, "OldText")
		hasnt(html, URL.fxold)
		hasnt(html, "img:")
		hasnt(html, "~fx")
	end)
	check("mixed " .. m[1] .. ": lane 12's turned crop drawn as a picture layer inside its element", function()
		local at = assert(string.find(html, 'data-id="crop"', 1, true))
		local close = assert(string.find(html, "</div>", at, true))
		local inner = string.sub(html, at, close + 400)
		has(inner, 'aria-hidden="true"', "picture layer")
		has(inner, "transform:matrix(", "the crop's turn")
		has(inner, "images/pic.png", "the picture as written")
	end)
	check("mixed " .. m[1] .. ": lane 11's mesh as a PNG layer for its box, sibling after", function()
		has(html, "/*mesh:", "mesh marker")
		has(html, "@400x240", "sized for its box")
		-- (lane 11 draws within a time budget: a busy host gets its stand-in)
		local drawn = string.find(html, "@400x240*/url(\"data:image/png;base64,", 1, true) ~= nil
		local stood = string.find(html, "@400x240!stand-in*/linear-gradient(", 1, true) ~= nil
		assert(drawn or stood, "the mesh PNG or its stand-in")
		print("  mesh in " .. m[1] .. ": " .. (if drawn then "PNG" else "stand-in (time budget)"))
		local a, b, c = string.find(html, 'data-id="mesh"', 1, true), string.find(html, 'data-id="sib"', 1, true), string.find(html, 'data-id="crop"', 1, true)
		assert(a and b and c and c < a and a < b, "order crop, mesh, sib")
	end)
end

check("mixed: a host where the mesh PNG can't be written falls back to a gradient stand-in", function()
	-- (lane 11 draws into a `buffer`; a host without one fails there, which
	-- this stands in for by failing the drawing step itself)
	local Paint = require("../tab/mesh_paint")
	local tess = Paint.tessellate
	Paint.tessellate = function()
		error("attempt to index nil with 'create' (no buffer library)")
	end
	MH.forget()
	local ok, html = pcall(export, {})
	Paint.tessellate = tess
	MH.forget()
	assert(ok, tostring(html))
	has(html, "/*mesh:", "marker kept")
	has(html, "!stand-in*/linear-gradient(90deg", "stand-in gradient")
	hasnt(html, "data:image/png", "no PNG")
	has(html, URL.fxok, "the still unaffected")
	print("@@fallback\n" .. (string.match(html, "/%*mesh:[^\n;]*") or "?") .. "\n@@end")
end)

local function io_for(log)
	return {
		export = function(doc, ids, opts)
			opts.shaderLinks, opts.sizes = LINKS, SIZES
			return Export.html(doc, ids, opts)
		end,
		timeline = function()
			return nil
		end,
		image = function(url)
			local key = LINKS[url]
			return if key then { key = string.sub(key, 5), mime = "image/png", base64 = "U1RJTEw=" } else nil
		end,
		write = function(path, data, b64)
			table.insert(log, { path = path, n = #data, data = if b64 then nil else data })
			return "/scratch/out/" .. path
		end,
	}
end

check("mixed delivery: a stand-in mesh is said in the preflight", function()
	local Paint = require("../tab/mesh_paint")
	local tess = Paint.tessellate
	Paint.tessellate = function()
		error("no buffer library")
	end
	MH.forget()
	local ok, out = pcall(Ext.build, { did = "d1", name = "Mixed", doc = deep(DOC) }, { did = "d1", ids = { "pg" }, assets = "embed", motion = false }, io_for({}))
	Paint.tessellate = tess
	MH.forget()
	assert(ok, tostring(out))
	local all = {}
	for _, p in out.preflight do
		table.insert(all, p.level .. ":" .. p.text)
	end
	has(table.concat(all, "\n"), "warn:1 mesh gradient is a plain gradient stand-in: this export couldn't draw it")
end)

check("mixed delivery, embedded: still, crop and mesh inline; stale noted", function()
	MH.forget()
	local out = Ext.build({ did = "d1", name = "Mixed", doc = deep(DOC) }, { did = "d1", ids = { "pg" }, assets = "embed", motion = false }, io_for({}))
	hasnt(out.html, "lab:custom/")
	hasnt(out.html, "images/pic.png")
	hasnt(out.html, "img:")
	has(out.html, "data:image/png;base64,U1RJTEw=")
	local all = {}
	for _, p in out.preflight do
		table.insert(all, p.level .. ":" .. p.text)
	end
	local s = table.concat(all, "\n")
	has(s, "info:1 shader effect exported as a still")
	has(s, "warn:Shader effect with an out-of-date still, exported as its plain content: fxold")
	print("@@mixed-embed\n" .. s .. "\n@@end")
end)

check("mixed delivery, relative: still, crop and the large mesh PNG are files beside the page", function()
	MH.forget()
	local log = {}
	local out = Ext.build({ did = "d1", name = "Mixed", doc = deep(DOC) },
		{ did = "d1", ids = { "pg" }, assets = "relative", target = "folder", folder = "mixed", motion = false }, io_for(log))
	local paths = {}
	for _, w in log do
		table.insert(paths, w.path)
	end
	local p = table.concat(paths, ",")
	has(p, "assets/aa11.png", "the still")
	has(p, "assets/pic.png", "the crop's picture")
	has(p, "mixed/index.html", "the page")
	local page
	for _, w in log do
		if string.find(w.path, "index.html", 1, true) then
			page = w
		end
	end
	if not string.find(page.data, "!stand-in*/", 1, true) then -- (unless the time budget gave a stand-in)
		has(p, "assets/inline-", "the mesh PNG")
		has(page.data, 'url("assets/inline-', "referenced beside the page")
	end
	has(page.data, 'url(&quot;assets/pic.png&quot;)', "the crop's picture layer points at its file")
	assert(page and page.n < 60000, "the page without the mesh bytes: " .. tostring(page and page.n))
	print("@@mixed-relative\n" .. p .. "\n@@end")
end)

print(`p23_mixed_probe: {passed} passed, {failed} failed`)
