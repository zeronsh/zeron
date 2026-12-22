--!nonstrict
-- Lane 08 in a combined assembly: the real patched tab/canvas.luau, lane 01's
-- extension hub and the real extensions under a fake host (p08_fake.luau).
--
--   luau tab/p08_canvas_harness.luau -a <variant>
--
-- variant  solo    lanes 01, 08
--          combo   lanes 01, 04, 08, 12 (as 01 merged it), 21
--          head12  combo with lane 12's newer paste modules
--
-- Ctrl+V with mixed clipboards (Figma HTML, SVG text, a picture, a Lab clip,
-- plain text) makes exactly one insertion, whether the Canvas has focus or
-- the key comes through the editor (lane 01's Ext.key first). Priority:
-- Figma layers (21), a Lab clip (12), SVG (12, else 08), a picture (12), the
-- board's own paste. With lane 04: drawn polygons and icons follow pixel
-- snapping, and keep fractions with it off.

local VARIANT = ... or "solo"
local Fake = require("../p08_fake")
local Pan = Fake.Pan
local state = Pan.state

local edits = {}
local toasts = {}
-- (zgx states also take `set_key(path, v)`: one key deep inside)
do
	local base = Pan.ui.use_state
	Pan.ui.use_state = function(v)
		local s = base(v)
		function s:set_key(path, x)
			local top = table.clone(self.v or {})
			local at = top
			for k = 1, #path - 1 do
				local nxt = table.clone(at[path[k]] or {})
				at[path[k]] = nxt
				at = nxt
			end
			at[path[#path]] = x
			self.v = top
		end
		return s
	end
end
local selected = state({})
local root = { id = "a", v = 1, nodes = { { id = "a", t = "frame", box = { x = 0, y = 0, w = 400, h = 300 } } } }
local roots = state({ root })
roots.rev = 1
local live = {}
function roots:set_live(ri, l)
	live[ri] = l or nil
end
function roots:live_at(ri)
	return live[ri] ~= nil
end
local source = {
	did = "d1",
	roots = roots,
	selection = selected,
	dark = state(false),
	flashes = state({}),
	edit = function(ops, label, eo)
		table.insert(edits, { ops = ops, label = label })
		if eo and eo.done then
			eo.done(true, { ids = { "new" .. #edits } })
		end
	end,
	select = function(ids)
		selected:set(ids)
	end,
	undo = function() end,
	redo = function() end,
	copy = function() end,
}

local api
local tool = state("move")
local Canvas = require("./canvas")
Canvas({ source = source, id = "t", tool = tool, expose = function(a)
	api = a
end })
local board
for _, p in Pan.overlays do
	if p.id == "design-canvas-t" then
		board = p
	end
end
assert(board and api, "canvas not built")
api.view:set({ x = 0, y = 0, zoom = 1 })

-- lane 01's editor context, registered as the patched shell does
local CanvasP08 = require("./canvas_p08")
local okh, Ext = pcall(function()
	return require("./parity_ext")
end)
local ext_ctx = {
	source = source,
	edit = source.edit,
	L = {},
	selection = function()
		return selected:peek() or {}
	end,
	api = function()
		return api
	end,
	toast = function(t, b, tone)
		table.insert(toasts, { title = t, body = b, tone = tone })
	end,
}
CanvasP08.set_ext_ctx(source, ext_ctx)

local has12 = pcall(function()
	return require("./media_clipboard")
end)
local has21 = pcall(function()
	return require("./fig_flow")
end)
if has12 then
	-- (no pixels to encode under the fake host)
	local Media = require("./media_clipboard")
	Media.encode = function(_bitmap, done)
		done("UE5H", 12, 8)
	end
end

local failures, checks = 0, 0
local function check(ok, what)
	checks += 1
	if not ok then
		failures += 1
		print("FAIL " .. what)
	end
end

local function ctrl_v()
	return { key = "v", shift = false, ctrl = true, alt = false, meta = false, cmd = true, repeat_ = false, editing = false }
end

-- The insertions one Ctrl+V made: edits that add layers, and Figma pastes
-- (the service inserts those itself).
local function insertions(): ({ string }, number)
	local out = {}
	for _, e in edits do
		for _, op in e.ops or {} do
			if op.op == "paste" or op.op == "insert" then
				table.insert(out, (e.label or "?") .. ":" .. op.op .. (if op.clip then "+clip" else ""))
			end
		end
	end
	for _, c in Fake.calls do
		if c.name == "fig_paste" then
			table.insert(out, "fig_paste")
		end
	end
	return out, #out
end

local SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#f00"/></svg>'
local FIGMA = '<meta charset="utf-8"><span data-metadata="<!--(figmeta)eyJ9(/figmeta)-->"></span><span data-buffer="<!--(figma)ZmlnLWtpd2kAAAA(/figma)-->"></span>'
local BITMAP = { w = 12, h = 8 }

Fake.results.fig_paste = { ids = { "fig1" }, kind = "figma" }
Fake.results.page_view = { current = "p1" }
Fake.results.p12_svg = { node = { type = "frame", name = "Pasted SVG", width = 40, height = 20, children = {} }, w = 40, h = 20 }
Fake.results.image_put = { key = "k1", w = 12, h = 8 }

local gaps = {}
-- `gap`: a known gap of another lane: at most one insertion, else noted
local function run(name: string, clip: any, via_editor: boolean, expect: string?, gap: string?)
	edits, toasts = {}, {}
	Fake.calls = {}
	Fake.clip = clip
	local k = ctrl_v()
	if via_editor then
		-- the shell: mark, the extensions' keys, then the Canvas's
		k.p08_ext = true
		local took = okh and Ext.key(ext_ctx, k)
		if not took then
			api.key(k)
		end
	else
		board.on_key(k)
	end
	Fake.tick()
	local list, n = insertions()
	local got = table.concat(list, ", ")
	if n ~= 1 then
		local seen = {}
		for _, c in Fake.calls do
			table.insert(seen, c.name)
		end
		for _, t in toasts do
			table.insert(seen, "toast " .. tostring(t.title) .. " " .. tostring(t.body))
		end
		got ..= " | calls: " .. table.concat(seen, ", ")
	end
	if gap and n ~= 1 then
		check(n == 0, `{name}: never two insertions, got {n} [{got}]`)
		table.insert(gaps, `{name}{if via_editor then " (editor)" else ""}: {gap} [{got}]`)
		return got
	end
	check(n == 1, `{name}{if via_editor then " (editor)" else ""}: one insertion, got {n} [{got}]`)
	if expect then
		check(string.find(got, expect, 1, true) ~= nil, `{name}{if via_editor then " (editor)" else ""}: expected {expect}, got [{got}]`)
	end
	return got
end

local results = {}
for _, via in { false, true } do
	-- what each variant must do; `nil`: only that it inserts once
	local mixed = run("figma+svg+png", { html = FIGMA, text = SVG, image = BITMAP, types = { ["image/png"] = "UE5H" } }, via,
		if VARIANT == "solo" then "Paste SVG:insert" elseif VARIANT == "head12" then "fig_paste" else nil)
	local svgpng = run("svg+png", { text = SVG, image = BITMAP }, via, if has12 and VARIANT == "head12" then "Paste SVG:paste" elseif VARIANT == "solo" then "Paste SVG:insert" else nil)
	-- (combo: lane 12 as 01 merged it last; either its picture paste or, while
	-- its key failed, the board's)
	local png = run("png", { image = BITMAP }, via, if VARIANT == "head12" then "Paste image" elseif VARIANT == "solo" then "Paste:paste" else nil)
	-- (a Lab clip with its SVG text: never lane 08's SVG paste. With lane 12,
	-- p08_clip_harness.luau checks real clips between windows end to end.)
	local clipm = "(p08_clip_harness)"
	if VARIANT == "solo" then
		clipm = run("lab clip", { types = { ["application/x-design-lab-clip"] = '{"zeronDesignClip":1}' }, text = SVG }, via, "Paste:paste")
	end
	local text = run("plain text", { text = "hello" }, via, "Paste:paste")
	results[via] = { mixed, svgpng, png, clipm, text }
end
for via, r in results do
	print(`{VARIANT} {if via then "editor" else "canvas"}: figma+svg+png -> {r[1]}; svg+png -> {r[2]}; png -> {r[3]}; lab clip -> {r[4]}; text -> {r[5]}`)
end

-- The palette's Paste SVG and Import SVG file skip the extensions: SVG here, once.
do
	edits, toasts = {}, {}
	Fake.calls = {}
	Fake.clip = { text = "words" }
	CanvasP08.import_once(SVG, "logo")
	api.key({ key = "v", cmd = true, shift = false, alt = false, p08_ext = true })
	local list, n = insertions()
	check(n == 1 and list[1] == "Import SVG:insert", "import: one insert, got " .. table.concat(list, ", "))
end

-- Drawing (lane 04's pixel snapping, when present).
local okc, Prefs = pcall(function()
	return require("./cam_prefs")
end)
local function draw(t: string, x0, y0, x1, y1): any
	edits = {}
	tool:set(t)
	local function at(x, y)
		return { x = x, y = y, local_x = x, local_y = y, shift = false, ctrl = false, alt = false, meta = false, cmd = false, clicks = 1, button = "left" }
	end
	board.on_press(at(x0, y0))
	if x1 then
		board.on_pointer_move(at((x0 + x1) / 2, (y0 + y1) / 2))
		board.on_pointer_move(at(x1, y1))
		board.on_release(at(x1, y1))
	else
		board.on_release(at(x0, y0))
	end
	Fake.tick()
	for _, e in edits do
		for _, op in e.ops or {} do
			if op.op == "insert" then
				return op
			end
		end
	end
	return nil
end
local function xy(op): (number?, number?)
	if not op then
		return nil, nil
	end
	local at = op.at or {}
	return at.x or op.x or op.node.x, at.y or op.y or op.node.y
end

local poly = draw("polygon", 10.3, 20.6, 90.2, 80.9)
check(poly ~= nil and poly.node.type == "polygon" and poly.node.polygonCount == 3, "polygon drawn")
local ic = draw("icon", 50.4, 50.4)
check(ic ~= nil and ic.node.type == "icon" and ic.node.width == 24 and ic.node.height == 24, "icon placed 24 x 24 by a click")
local line = draw("line", 10.2, 10.2, 60.7, 40.7)
check(line ~= nil and line.node.name == "Line" and type(line.node.geometry) == "string", "the line tool still draws lines (not taken by lane 08)")
if VARIANT ~= "solo" and okc and type(Prefs) == "table" and Prefs.set then
	Prefs.set("snap_pixels", true)
	local p1 = draw("polygon", 10.3, 20.6, 90.2, 80.9)
	local px, py = xy(p1)
	check(p1 and px == math.floor(px) and py == math.floor(py) and p1.node.width == math.floor(p1.node.width), `snapping on: whole points ({px}, {py}, {p1 and p1.node.width})`)
	local i1 = draw("icon", 50.4, 50.4)
	local ix, iy = xy(i1)
	check(i1 and ix == math.floor(ix) and iy == math.floor(iy), `snapping on: icon at whole points ({ix}, {iy})`)
	local l1 = draw("line", 10.2, 10.2, 60.7, 40.7)
	check(l1 and type(l1.node.geometry) == "string" and string.find(l1.node.geometry, ".5", 1, true) ~= nil, `snapping on: line ends on pixel centres ({l1 and l1.node.geometry})`)
	Prefs.set("snap_pixels", false)
	local p2 = draw("polygon", 10.3, 20.6, 90.2, 80.9)
	local qx, qy = xy(p2)
	check(p2 and (qx ~= math.floor(qx) or qy ~= math.floor(qy) or p2.node.width ~= math.floor(p2.node.width)), `snapping off: fractions kept ({qx}, {qy}, {p2 and p2.node.width})`)
	local i2 = draw("icon", 50.4, 50.4)
	local jx = xy(i2)
	check(i2 and math.abs(jx - 38.4) < 0.011, `snapping off: icon keeps fractions ({jx})`)
	print(`{VARIANT} draw: snap on polygon ({px}, {py}) icon ({ix}, {iy}) line {l1 and l1.node.geometry}; off polygon ({qx}, {qy}) icon {jx}`)
end

for _, g in gaps do
	print("GAP " .. g)
end
print(`p08 canvas {VARIANT}: {checks - failures} passed, {failures} failed, {#gaps} known gaps of other lanes`)
if failures > 0 then
	error("failures")
end
