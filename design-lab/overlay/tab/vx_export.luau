--!nonstrict
-- Lane 22: export from the editor window (contract: reports/export.md).
--
--   VX.pdf(ctx, opts)       vector PDF, one page a frame, raster pieces drawn here
--   VX.svg(ctx, opts)       SVG file (one frame) or .zip (several), text outlined
--   VX.copy_svg(ctx, opts)  the selection's SVG on the clipboard
--   VX.raster(ctx, opts)    PNG / JPEG / WebP at a scale; tiled .zip past 64 MP
--   VX.plan(w, h, scale)    pixel size, tiles, what fits where
--
-- opts: { ids?, scope? = "selection" | "page" | "document", page?, format?,
--   scale?, quality?, outline?, tiles?, partial?, title?, labels?, bookmarks?,
--   file? (a picked file: no dialog), status? (fn(text)) }
-- Each returns { file?, note?, warnings } or raises an error text.
-- The service (engine/ext/p22_export.luau) builds the documents: the window
-- draws only what a vector file can't hold (live shaders, angular paints...)
-- with the Canvas's own drawing, so those pieces look as on the board.
local VX = {}

local env: any = {}
local function ui(): any
	if not env.ui then
		env.ui = require("./pointer").ui
	end
	return env.ui
end
-- The window's SDK, bound explicitly as tab/lab.luau and tab/board.luau do
-- (zeron.luau keeps one per plugin id: the one init.luau made). There is no
-- `zeron` global in the window. A function, so tests can stand in for it.
function VX.window_zeron(): any
	local ok, make = pcall(function()
		return require("../zeron")
	end)
	if not ok or type(make) ~= "function" then
		return nil
	end
	return make("design-lab")
end
-- The plugin's service: injected (VX.use), else the window SDK's; anywhere
-- else a plain error, never a nil index.
local function service(): any
	if env.service then
		return env.service()
	end
	local ok_z, z = pcall(VX.window_zeron)
	z = if ok_z then z else nil
	if type(z) == "table" and type(z.service) == "function" then
		local s = z.service()
		if s ~= nil then
			return s
		end
	end
	error("Export needs the Design Lab window: no plugin service here", 0)
end
-- Tests: VX.use({ ui = fake, service = fn }).
function VX.use(e: any)
	env = e
end

VX.FILE_MAX = 256 * 1024 * 1024 -- bytes of pixels zgx writes to a file (about 64 MP)
VX.BACK_MAX = 32 * 1024 * 1024 -- bytes of pixels a picture handed back may hold (about 8.4 MP)
VX.TILE = 4096 -- pixels a side of one tile
VX.PIECE_PIXELS = 4 * 1024 * 1024 -- pixels of one raster piece in a vector file
VX.PIECE_SCALE = 2
VX.TIMEOUT = 120
VX.SCALES = { 0.5, 1, 1.5, 2, 3, 4 }
VX.QUALITY = {
	{ label = "Low", value = 60 },
	{ label = "Medium", value = 75 },
	{ label = "High", value = 90 },
	{ label = "Max", value = 100 },
}
VX.FORMATS = { "PNG", "JPEG", "WEBP", "SVG", "PDF" }
VX.DEFAULTS = { format = "PNG", scale = 1, quality = 90, scope = "selection", outline = true, tiles = false }

-- True when this lane's section replaces the built-in Export section
-- (tab/props.luau asks; the patch is in parity/p22_export.py).
function VX.replaces_builtin(): boolean
	local ok, index = pcall(function()
		return require("./parity_ext_index")
	end)
	if not ok or type(index) ~= "table" then
		return false
	end
	for _, ext in index do
		if type(ext) == "table" and ext.id == "22-export" then
			return true
		end
	end
	return false
end

local function message(err: any): string
	if type(err) == "table" then
		return tostring(err.message or err.error or err[1] or "failed")
	end
	local s = tostring(err)
	-- (a Luau error's "file:line: " prefix says nothing to a person)
	s = string.gsub(s, "^[^:\n]*%.luau:%d+: ", "")
	s = string.gsub(s, "^bad_params: ", "")
	return s
end
VX.message = message

local function await(p: any): any
	if p ~= nil and (type(p) == "table" or type(p) == "userdata") and p.await then
		return p:await()
	end
	return p
end

-- A service call, awaited: the result or an error with the service's words.
function VX.call(name: string, args: any, timeout: number?): any
	local ok, res = pcall(function()
		return await(service():call(name, args, { timeout = timeout or VX.TIMEOUT }))
	end)
	if not ok then
		error(message(res), 0)
	end
	if type(res) == "table" and res.error then
		error(message(res.error), 0)
	end
	return res
end

-- ── sizes ────────────────────────────────────────────────────────────────

function VX.pixels(w: number, h: number, scale: number): (number, number)
	return math.max(1, math.ceil(w * scale - 1e-6)), math.max(1, math.ceil(h * scale - 1e-6))
end

-- zgx sizes a picture in f32: ceil(width * scale) pixels, `width` then
-- mapped onto them. A width of `px / scale` can come out a pixel wider
-- (7x: 57 px asked, 58 made), stretching that picture and putting a seam
-- between tiles. The width (points) whose f32 product is exactly `px`.
local function f32(v: number): number
	return (string.unpack("<f", string.pack("<f", v)))
end
local function f32_step(v: number, dir: number): number
	local bits = string.unpack("<I4", string.pack("<f", v))
	return (string.unpack("<f", string.pack("<I4", bits + dir)))
end
function VX.span(px: number, scale: number): number
	local s = f32(scale)
	local w = f32(px / scale)
	for _ = 1, 64 do
		local got = math.ceil(f32(w * s))
		if got > px then
			w = f32_step(w, -1)
		elseif got < px then
			w = f32_step(w, 1)
		else
			break
		end
	end
	return w
end
-- (zgx's pixels for a width and scale, as it computes them)
function VX.zgx_pixels(w: number, scale: number): number
	return math.ceil(f32(f32(w) * f32(scale)))
end

-- What a w×h point layer makes at `scale`: pixel size, megapixels, whether
-- one file holds it, the tile grid when it doesn't (or when tiles are asked).
function VX.plan(w: number, h: number, scale: number, tiles: boolean?): any
	local pw, ph = VX.pixels(w, h, scale)
	local bytes = pw * ph * 4
	local split = tiles == true or bytes > VX.FILE_MAX
	local nx, ny = 1, 1
	if split then
		nx, ny = math.ceil(pw / VX.TILE), math.ceil(ph / VX.TILE)
	end
	return {
		w = pw,
		h = ph,
		mp = pw * ph / 1e6,
		fits_file = bytes <= VX.FILE_MAX,
		fits_back = bytes <= VX.BACK_MAX,
		tiled = split and nx * ny > 1,
		cols = nx,
		rows = ny,
	}
end

local function fmt_mp(mp: number): string
	if mp >= 10 then
		return string.format("%.0f MP", mp)
	end
	return string.format("%.1f MP", mp)
end

-- "2400 x 1600 px", "3 files, 12.4 MP", "16000 x 9000 px in 12 tiles".
function VX.describe(plans: { any }): string
	if #plans == 0 then
		return ""
	end
	if #plans == 1 then
		local p = plans[1]
		local s = `{p.w} x {p.h} px`
		if p.tiled then
			s ..= ` in {p.cols * p.rows} tiles`
		elseif p.mp >= 1 then
			s ..= `, {fmt_mp(p.mp)}`
		end
		return s
	end
	local mp, tiles = 0, 0
	for _, p in plans do
		mp += p.mp
		if p.tiled then
			tiles += 1
		end
	end
	local s = `{#plans} files, {fmt_mp(mp)}`
	if tiles > 0 then
		s ..= `, {tiles} tiled`
	end
	return s
end

function VX.fmt_scale(s: number): string
	return if s == math.floor(s) then `{math.floor(s)}x` else `{string.format("%g", s)}x`
end

-- A scale that keeps a w×h piece under PIECE_PIXELS (and at most PIECE_SCALE).
function VX.piece_scale(w: number, h: number): number
	local s = math.min(VX.PIECE_SCALE, math.sqrt(VX.PIECE_PIXELS / math.max(1, w * h)))
	return math.max(0.05, math.floor(s * 100) / 100)
end

-- ── names ────────────────────────────────────────────────────────────────

function VX.safe(n: string?): string
	local base = string.gsub(n or "", "[\\/:%*%?\"<>|%c]", "_")
	base = string.gsub(base, "^[%s%.]+", "")
	base = string.gsub(base, "%s+$", "")
	return if base == "" then "layer" else base
end

-- Unique entry names in a zip ("Card", "Card-2"; a zip refuses a name twice).
function VX.namer(): (string, string) -> string
	local taken: { [string]: boolean } = {}
	return function(base: string, ext: string): string
		local nm = `{base}.{ext}`
		local k = 1
		while taken[string.lower(nm)] do
			k += 1
			nm = `{base}-{k}.{ext}`
		end
		taken[string.lower(nm)] = true
		return nm
	end
end

-- A frame's name in an export: the page as a folder for page / document
-- scope, "Name (Page)" for a selection reaching several pages (reports/pages.md §5).
local function entry_base(f: any, scope: string?): string
	if scope == "document" or (scope == "page" and f.path) then
		local path = f.path or f.file or f.name
		local parts = {}
		for seg in string.gmatch(path, "[^/]+") do
			table.insert(parts, VX.safe(seg))
		end
		return table.concat(parts, "/")
	end
	return VX.safe(f.file or f.name)
end
VX.entry_base = entry_base

local function filters(ext: string): any
	return { { string.upper(ext), { ext } } }
end

local function pick(o: any, title: string, name: string, ext: string): any
	if o.file then
		return o.file
	end
	return await(ui().save_file({ title = title, name = name, filters = filters(ext) } :: any))
end

local function scope_args(ctx: any, o: any): any
	local a: any = { did = ctx.source.did, scope = o.scope or "selection", page = o.page }
	if a.scope == "selection" then
		a.ids = o.ids or (ctx.selection and ctx.selection()) or {}
		if #a.ids == 0 then
			error("Select a layer to export", 0)
		end
	end
	return a
end

local function say(o: any, s: string)
	if o.status then
		o.status(s)
	end
end

-- ── mesh gradients (lane 11) ready before pixels are drawn ──────────────

VX.MESH_WAIT = 4000 -- ms a cold mesh bitmap may take

local function mesh_draw(): any
	if env.mesh_draw ~= nil then
		return env.mesh_draw or nil
	end
	local ok, MD = pcall(function()
		return require("./mesh_draw")
	end)
	return if ok and type(MD) == "table" and type(MD.bitmap) == "function" then MD else nil
end

-- The mesh paints the Canvas draws for these layers and what's inside them:
-- { { p, w, h, name } }.
function VX.meshes(ctx: any, ids: { string }): { any }
	local roots = ctx.source and ctx.source.roots
	local list = if roots and roots.peek then roots:peek() else nil
	local out = {}
	if type(list) ~= "table" then
		return out
	end
	local want: { [string]: boolean } = {}
	for _, id in ids do
		want[id] = true
	end
	for _, root in list do
		local nodes = if type(root) == "table" then (root.nodes or root) else {}
		local i = 1
		while i <= #nodes do
			local it = nodes[i]
			if type(it) == "table" and want[it.id] then
				for k = i, math.min(#nodes, i + (it.n or 0)) do
					local x = nodes[k]
					for _, p in (x and x.fill) or {} do
						if p.k == "mesh" and p.mesh then
							table.insert(out, { p = p, w = x.box and x.box.w or 1, h = x.box and x.box.h or 1, name = x.name or x.id })
						end
					end
				end
				i += (it.n or 0) + 1
			else
				i += 1
			end
		end
	end
	return out
end

-- Waits until lane 11 has every mesh bitmap these layers need, so a cold
-- export never draws a mesh's linear stand-in. Raises when one isn't ready.
function VX.meshes_ready(ctx: any, ids: { string }, wait: number?)
	local MD = mesh_draw()
	if not MD then
		return
	end
	local list = VX.meshes(ctx, ids)
	if #list == 0 then
		return
	end
	if type(MD.ready) == "function" then
		-- (lane 11's promise API, when it has one)
		for _, m in list do
			if await(MD.ready(m.p, m.w, m.h)) == false then
				error(`The mesh gradient on {m.name} couldn't be drawn`, 0)
			end
		end
		return
	end
	local left = wait or VX.MESH_WAIT
	while true do
		local pending = nil
		for _, m in list do
			if MD.bitmap(m.p, m.w, m.h) == nil then
				pending = m
				break
			end
		end
		if not pending then
			return
		end
		if left <= 0 then
			error(`The mesh gradient on {pending.name} isn't ready to draw. Try again in a moment.`, 0)
		end
		await(ui().sleep(50))
		left -= 50
	end
end

-- ── live shaders (lane 15) as the board shows them ──────────────────────

local function motion(): any
	if env.motion ~= nil then
		return env.motion or nil
	end
	local ok, Mo = pcall(function()
		return require("./motion")
	end)
	return if ok and type(Mo) == "table" and type(Mo.board) == "function" then Mo else nil
end

-- A drawing run as the board runs its own: live shader frames, and lane
-- 15's shader effects composed (without it every capture shows posters and
-- an effect's plain content).
function VX.live(draw: any): any
	local Mo = motion()
	local MD = mesh_draw()
	local inner = draw
	if MD and type(MD.final) == "function" then
		-- (lane 11: meshes as triangles at the picture's own size, never a
		-- board bitmap, inside Motion.board)
		inner = function(c: any, ...)
			MD.final(draw, c, ...)
		end
	end
	if not Mo then
		return inner
	end
	return function(c: any, ...)
		Mo.board(inner, c, ...)
	end
end

-- Whether a live stream (`fxl`, an effect's output) has a frame now.
function VX.has_frame(live_id: string): boolean
	local Mo = motion()
	if not Mo or type(Mo.frame) ~= "function" then
		return false
	end
	local got = nil
	pcall(Mo.board, function()
		got = Mo.frame(live_id)
	end)
	return got ~= nil
end

VX.EFFECT_WAIT = 3000
-- Waits for a shader effect's frame; raises when none comes (its plain
-- content is never exported in its place).
function VX.effect_ready(live_id: string, name: string?, wait: number?)
	local left = wait or VX.EFFECT_WAIT
	while not VX.has_frame(live_id) do
		if left <= 0 then
			error(`The shader effect on {name or "a layer"} has no frame yet. Show it on the board, then export again.`, 0)
		end
		await(ui().sleep(50))
		left -= 50
	end
end

-- Shader effects under these layers (their output streams): { { fxl, name } }.
function VX.effects(ctx: any, ids: { string }): { any }
	local roots = ctx.source and ctx.source.roots
	local list = if roots and roots.peek then roots:peek() else nil
	local out = {}
	if type(list) ~= "table" then
		return out
	end
	local want: { [string]: boolean } = {}
	for _, id in ids do
		want[id] = true
	end
	for _, root in list do
		local nodes = if type(root) == "table" then (root.nodes or root) else {}
		local i = 1
		while i <= #nodes do
			local it = nodes[i]
			if type(it) == "table" and want[it.id] then
				for k = i, math.min(#nodes, i + (it.n or 0)) do
					local x = nodes[k]
					if x and type(x.fxl) == "string" then
						table.insert(out, { fxl = x.fxl, name = x.name or x.id })
					end
				end
				i += (it.n or 0) + 1
			else
				i += 1
			end
		end
	end
	return out
end

-- ── raster pieces of vector files ───────────────────────────────────────

-- One slot's picture (PNG base64) from the Canvas's drawing of its layer,
-- clipped to the slot's rectangle (frame origin fx, fy plus x, y). Nil and
-- why when the layer isn't on the open page.
-- The canvas's items around a layer: its root's nodes and its index.
function VX.find(ctx: any, id: string): (any, number?)
	local roots = ctx.source and ctx.source.roots
	local list = if roots and roots.peek then roots:peek() else nil
	for _, root in (if type(list) == "table" then list else {}) do
		local nodes = if type(root) == "table" then root.nodes else nil
		for k, it in nodes or {} do
			if type(it) == "table" and it.id == id then
				return root, k
			end
		end
	end
	return nil, nil
end

local function draw_mod(): any
	if env.draw ~= nil then
		return env.draw or nil
	end
	local ok, D = pcall(function()
		return require("./draw")
	end)
	return if ok and type(D) == "table" and type(D.draw_root) == "function" then D else nil
end

-- The item with only some effects, nothing painted of its own and nothing
-- inside: its shadows, inner shadows or background blur alone.
local function only(it: any, keep: (e: any) -> boolean): any
	local c = table.clone(it)
	local fx = {}
	for _, e in it.fx or {} do
		if keep(e) then
			table.insert(fx, e)
		end
	end
	c.fx, c.fill, c.stroke, c.text, c.icon, c.n = fx, {}, nil, nil, nil, 0
	if c.t == "text" then
		c.t = "rect"
	end
	return c
end
VX._only = only

-- A piece's drawing (fn(c, w, h)) by its mode, or nil and why.
function VX.piece_drawing(ctx: any, s: any): (any, string?)
	local mode = s.mode or "full"
	-- (inner shadows, background and layer blur come from lane 10's
	-- compositor in draw_root: without it the piece would come out plain)
	if mode == "inner" or mode == "backdrop" or s.why == "a layer blur" then
		local D = draw_mod()
		if not D or D.fx == nil then
			return nil, "this canvas can't draw it"
		end
	end
	if mode == "full" then
		local api = ctx.api and ctx.api()
		if not api or not api.render_layer then
			return nil, "no canvas"
		end
		-- (a shader effect: its source and output item together, lane 15)
		local draws = {}
		for k, id in s.ids or { s.id } do
			local ok, measured, d = pcall(api.render_layer, id, 1, { measure = true, draw = true })
			if ok and measured == true and type(d) == "table" and type(d.draw) == "function" then
				table.insert(draws, d.draw)
			elseif k == 1 then
				return nil, "not on the open page"
			else
				-- (never the source alone: its output is what the board shows)
				return nil, "its shader effect isn't drawn on the open page"
			end
		end
		return function(c: any, w: number, h: number)
			for _, draw in draws do
				draw(c, w, h)
			end
		end, nil
	end
	local D = draw_mod()
	local root, at = VX.find(ctx, s.id)
	if not D or not root or not at then
		return nil, "not on the open page"
	end
	local it = root.nodes[at]
	local nodes
	if mode == "shadow" then
		nodes = { only(it, function(e: any): boolean
			return e.k == "shadow" and not e.inner
		end) }
	elseif mode == "inner" then
		nodes = { only(it, function(e: any): boolean
			return e.k == "shadow" and e.inner == true
		end) }
	elseif mode == "backdrop" then
		-- everything painted before it in its root, then its background blur
		nodes = table.move(root.nodes, 1, at - 1, 1, {})
		table.insert(nodes, only(it, function(e: any): boolean
			return e.k == "bgblur"
		end))
	else
		return nil, `unknown piece {mode}`
	end
	local part = { nodes = nodes, op0 = if mode == "backdrop" then root.op0 else nil }
	return function(c: any)
		D.draw_root(c, part)
	end, nil
end

function VX.draw_piece(ctx: any, s: any): (string?, string?)
	local draw, why = VX.piece_drawing(ctx, s)
	if not draw then
		return nil, why
	end
	local warm_ok, warm_err = pcall(VX.meshes_ready, ctx, { s.id })
	if warm_ok and s.fxl then
		warm_ok, warm_err = pcall(VX.effect_ready, s.fxl, s.id)
	end
	if not warm_ok then
		return nil, message(warm_err)
	end
	local sc = VX.piece_scale(s.w, s.h)
	local good, png = pcall(function()
		return await(ui().render_canvas(VX.live(draw), {
			width = math.max(1, s.w), height = math.max(1, s.h), scale = sc,
			x = (s.fx or 0) + s.x, y = (s.fy or 0) + s.y,
		}))
	end)
	if not good or type(png) ~= "string" then
		return nil, message(png)
	end
	return png, nil
end

local function missing_error(missing: { any }): string
	local names = {}
	for i, m in missing do
		if i > 4 then
			table.insert(names, `{#missing - 4} more`)
			break
		end
		table.insert(names, `{m.frame_name or m.frame or "frame"} ({m.why}, {m.reason})`)
	end
	return `{#missing} raster piece(s) couldn't be drawn: {table.concat(names, "; ")}. Open their page, or export with missing pieces allowed.`
end

-- ── PDF ──────────────────────────────────────────────────────────────────

-- A vector PDF: text as text (embedded fonts or the standard fonts), paths
-- as paths, images as images; one page a frame in the order asked (ids as
-- given, or pages then layers for page / document scope); bookmarks and
-- page labels by frame and page name. Lane 23 passes ids in slide order.
function VX.pdf(ctx: any, o: any?): any
	o = o or {}
	local a = scope_args(ctx, o)
	a.format = "pdf"
	a.title, a.labels, a.bookmarks = o.title, o.labels, o.bookmarks
	say(o, "Preparing PDF")
	local job = VX.call("vx_export", a)
	local ticket = job.ticket
	local ok, res = pcall(function()
		if not job.pages or #job.pages == 0 then
			error("Nothing to export", 0)
		end
		local first = job.pages[1]
		local name = o.name or (if #job.pages == 1 then VX.safe(first.name) else VX.safe(o.title or first.page_name or "export"))
		local file = pick(o, "Export PDF", `{name}.pdf`, "pdf")
		if not file then
			return nil
		end
		local missing = {}
		for i, s in job.slots or {} do
			say(o, `Drawing piece {i} of {#job.slots}`)
			local png, why = VX.draw_piece(ctx, s)
			if png then
				VX.call("vx_piece", { ticket = ticket, key = s.key, png = png })
			else
				s.reason = why
				s.frame_name = job.pages[s.page] and job.pages[s.page].name
				table.insert(missing, s)
			end
		end
		if #missing > 0 and o.partial ~= true then
			error(missing_error(missing), 0)
		end
		say(o, "Writing PDF")
		local done = VX.call("vx_finish", { ticket = ticket, partial = o.partial == true, title = o.title, labels = o.labels, bookmarks = o.bookmarks })
		for i = 1, done.parts do
			local part = VX.call("vx_part", { ticket = ticket, i = i })
			await(ui().write_file(file, { base64 = part.base64 }, if i == 1 then nil else { append = true } :: any))
		end
		local note = `{#job.pages} page{if #job.pages == 1 then "" else "s"}`
		if done.missing and done.missing > 0 then
			note ..= `, {done.missing} piece(s) left out`
		end
		return { file = file, note = note, warnings = job.warnings or {}, pages = #job.pages, bytes = done.bytes }
	end)
	if not ok or res == nil then
		pcall(VX.call, "vx_cancel", { ticket = ticket })
	end
	if not ok then
		error(message(res), 0)
	end
	return res or { cancelled = true, warnings = {} }
end

-- ── SVG ──────────────────────────────────────────────────────────────────

-- Slots filled with the window's drawings: the SVG text and what's missing.
function VX.fill_slots(ctx: any, f: any): (string, { any })
	local pieces: { [number]: string } = {}
	local missing = {}
	for _, s in f.slots or {} do
		local png, why = VX.draw_piece(ctx, s)
		if png then
			pieces[s.slot] = png
		else
			s.reason = why
			s.frame_name = f.name
			table.insert(missing, s)
		end
	end
	local svg = string.gsub(f.svg, '<image data%-vx%-slot="(%d+)"([^>]-) href=""/>', function(n: string, rest: string)
		local b64 = pieces[tonumber(n) :: number]
		if not b64 then
			return nil
		end
		return `<image data-vx-slot="{n}"{rest} href="data:image/png;base64,{b64}"/>`
	end)
	return svg, missing
end

local function svg_files(ctx: any, o: any): (any, { any })
	local a = scope_args(ctx, o)
	a.format = "svg"
	a.outline = o.outline ~= false
	local res = VX.call("vx_export", a)
	local files = res.files or {}
	if #files == 0 then
		error("Nothing to export", 0)
	end
	local all_missing = {}
	for _, f in files do
		local svg, missing = VX.fill_slots(ctx, f)
		f.svg = svg
		for _, m in missing do
			table.insert(all_missing, m)
		end
		-- (what the service couldn't draw, a mesh without a raster there: missing too)
		for _, why in f.dropped or {} do
			table.insert(all_missing, { frame_name = f.name, why = why, reason = "the service couldn't draw it" })
		end
	end
	if #all_missing > 0 and o.partial ~= true then
		error(missing_error(all_missing), 0)
	end
	return res, all_missing
end

function VX.svg(ctx: any, o: any?): any
	o = o or {}
	say(o, "Preparing SVG")
	local res, missing = svg_files(ctx, o)
	local files = res.files
	local scope = o.scope or "selection"
	local file
	if #files == 1 then
		file = pick(o, "Export SVG", `{VX.safe(files[1].file or files[1].name)}.svg`, "svg")
		if not file then
			return { cancelled = true, warnings = {} }
		end
		await(ui().write_file(file, files[1].svg))
	else
		if not ui().zip then
			error("This Zeron can't write a .zip: export one layer at a time", 0)
		end
		file = pick(o, "Export SVG", "export.zip", "zip")
		if not file then
			return { cancelled = true, warnings = {} }
		end
		local z = ui().zip(file)
		local name = VX.namer()
		for i, f in files do
			say(o, `Writing {i} of {#files}`)
			await(z:add(name(entry_base(f, scope), "svg"), f.svg))
		end
		await(z:close())
	end
	local note = `{#files} file{if #files == 1 then "" else "s"}`
	if #missing > 0 then
		note ..= `, {#missing} piece(s) left out`
	end
	return { file = file, note = note, warnings = res.warnings or {} }
end

-- The selection's SVG on the clipboard: one frame's document, or several
-- frames as one document side by side would mislead, so the first frame only
-- and a note saying how many weren't copied.
function VX.copy_svg(ctx: any, o: any?): any
	o = o or {}
	local res = svg_files(ctx, o)
	local f = res.files[1]
	local content: any = { text = f.svg, types = { ["image/svg+xml"] = f.svg } }
	local ok, why = pcall(function()
		await(ui().clipboard.write(content))
	end)
	if not ok then
		-- (an older zgx takes text only)
		local ok2, why2 = pcall(function()
			await(ui().clipboard.write(f.svg))
		end)
		if not ok2 then
			error(`Couldn't use the clipboard: {message(why2 or why)}`, 0)
		end
	end
	local note = if #res.files > 1 then `Copied {VX.safe(f.name)}, export the others as a file` else nil
	return { note = note, warnings = res.warnings or {}, svg = f.svg }
end

-- ── raster ───────────────────────────────────────────────────────────────

local caps_state: any = nil
-- What the running zgx encodes ({ jpeg, webp }), probed once a window with a
-- 1×1 picture (an older zgx gives a PNG whatever it's asked).
function VX.caps(): any
	if caps_state then
		return caps_state
	end
	local U = ui()
	caps_state = U.state("vx.export.caps", { jpeg = false, webp = false, zip = U.zip ~= nil, probed = false })
	U.after(0, function()
		U.task(function()
			local got = { zip = U.zip ~= nil, probed = true }
			for fmt, magic in { jpeg = "/9j/", webp = "UklGR" } do
				local ok, b64 = pcall(function()
					return await(U.render_canvas(function(c: any)
						c:fill(U.path():rect(0, 0, 1, 1), "#ffffffff")
					end, { width = 1, height = 1, scale = 1, format = fmt } :: any))
				end)
				got[fmt] = ok and type(b64) == "string" and string.sub(b64, 1, #magic) == magic
			end
			caps_state:set(got)
		end)
	end)
	return caps_state
end

local function ext_of(fmt: string): string
	fmt = string.lower(fmt)
	return if fmt == "jpeg" then "jpg" else fmt
end

local function encode_opts(fmt: string, quality: number?): any
	fmt = string.lower(fmt)
	if fmt == "png" then
		return {}
	end
	local o: any = { format = fmt }
	if fmt == "jpeg" then
		o.quality = math.clamp(math.floor(quality or 90), 1, 100)
	end
	return o
end

-- A frame's drawing from the Canvas: { w, h, x, y, draw } or nil and why.
function VX.drawing(ctx: any, id: string): (any, string?)
	local api = ctx.api and ctx.api()
	if not api or not api.render_layer then
		return nil, "no canvas"
	end
	local ok, measured, d = pcall(api.render_layer, id, 1, { measure = true, draw = true })
	if not (ok and measured == true and type(d) == "table" and type(d.draw) == "function") then
		return nil, "not on the open page"
	end
	-- (a layer with a shader effect: its output item, lane 15's synthetic
	-- `<id>~fx` right after its subtree, drawn over it as on the board)
	local root, at = VX.find(ctx, id)
	local it = root and at and root.nodes[at]
	if it and type(it.fxl) == "string" then
		local ok2, m2, d2 = pcall(api.render_layer, id .. "~fx", 1, { measure = true, draw = true })
		if not (ok2 and m2 == true and type(d2) == "table" and type(d2.draw) == "function") then
			return nil, "its shader effect isn't drawn on the open page"
		end
		local own, out = d.draw, d2.draw
		d.draw = function(c: any, w: number, h: number)
			own(c, w, h)
			out(c, w, h)
		end
	end
	d.draw = VX.live(d.draw)
	return d, nil
end

-- Tiles of one oversized picture into a zip: base/r1-c1.ext ... plus a
-- manifest.json and an index.html laying them out at full size.
function VX.add_tiles(z: any, base: string, d: any, scale: number, plan: any, fmt: string, quality: number?): number
	local ext = ext_of(fmt)
	local enc = encode_opts(fmt, quality)
	local step = VX.TILE / scale -- points a tile covers
	local entries = {}
	local html = { `<!DOCTYPE html><meta charset="utf-8"><title>{base}</title><style>body\{margin:0\}div\{position:relative;width:{plan.w}px;height:{plan.h}px\}img\{position:absolute;display:block\}</style><div>` }
	for r = 1, plan.rows do
		for c = 1, plan.cols do
			local px0, py0 = (c - 1) * VX.TILE, (r - 1) * VX.TILE
			local pw, ph = math.min(VX.TILE, plan.w - px0), math.min(VX.TILE, plan.h - py0)
			local name = `r{r}-c{c}.{ext}`
			local o: any = { width = VX.span(pw, scale), height = VX.span(ph, scale), scale = scale, x = (d.x or 0) + (c - 1) * step, y = (d.y or 0) + (r - 1) * step }
			for k, v in enc do
				o[k] = v
			end
			await(z:add_canvas(`{base}/{name}`, d.draw, o))
			table.insert(entries, `\{"file":"{name}","row":{r},"col":{c},"x":{px0},"y":{py0},"w":{pw},"h":{ph}\}`)
			table.insert(html, `<img src="{name}" style="left:{px0}px;top:{py0}px;width:{pw}px;height:{ph}px">`)
		end
	end
	table.insert(html, "</div>")
	await(z:add(`{base}/manifest.json`, `\{"width":{plan.w},"height":{plan.h},"scale":{scale},"tile":{VX.TILE},"rows":{plan.rows},"cols":{plan.cols},"tiles":[{table.concat(entries, ",")}]\}`))
	await(z:add(`{base}/index.html`, table.concat(html)))
	return #entries
end

-- The frames an export covers, in order, with names (the service resolves
-- scope, pages and linked roots).
function VX.frames(ctx: any, o: any): { any }
	local a = scope_args(ctx, o)
	a.format = "list"
	local res = VX.call("vx_export", a)
	return res.frames or {}
end

-- The pixel plans of what a raster export would make (the inspector's preview).
function VX.preview(ctx: any, ids: { string }, scale: number, tiles: boolean?): { any }
	local plans = {}
	for _, id in ids do
		local d = VX.drawing(ctx, id)
		if d then
			table.insert(plans, VX.plan(d.w, d.h, scale, tiles))
		end
	end
	return plans
end

-- PNG, JPEG or WebP (lossless) at `scale`. One layer: its file, written by
-- zgx at full size (up to 64 MP); bigger, or `tiles`: a .zip of tiles.
-- Several: one .zip, an entry each, drawn on the zip's thread.
function VX.raster(ctx: any, o: any?): any
	o = o or {}
	local fmt = string.upper(o.format or "PNG")
	local scale = o.scale or 1
	if scale <= 0 or scale > 16 then
		error("Scale must be between 0.5x and 4x", 0)
	end
	local ext = ext_of(fmt)
	local enc = encode_opts(fmt, o.quality)
	local frames
	if o.scope == nil or o.scope == "selection" then
		frames = {}
		local ids = o.ids or (ctx.selection and ctx.selection()) or {}
		if #ids == 0 then
			error("Select a layer to export", 0)
		end
		-- (names from the service when it can, else the ids)
		local ok, listed = pcall(VX.frames, ctx, { ids = ids, scope = "selection" })
		if ok and #listed > 0 then
			frames = listed
		else
			for _, id in ids do
				table.insert(frames, { id = id, name = id })
			end
		end
	else
		frames = VX.frames(ctx, o)
	end
	if #frames == 0 then
		error("Nothing to export", 0)
	end
	local work = {}
	local off = {}
	for _, f in frames do
		local d, why = VX.drawing(ctx, f.id)
		if d then
			table.insert(work, { f = f, d = d, plan = VX.plan(d.w, d.h, scale, o.tiles) })
		else
			table.insert(off, `{f.name or f.id} ({why})`)
		end
	end
	if #off > 0 and o.partial ~= true then
		error(`Can't draw {table.concat(off, ", ")}. Open the page first.`, 0)
	end
	if #work == 0 then
		error("Nothing to export on the open page", 0)
	end
	local warm = {}
	for _, w in work do
		table.insert(warm, w.f.id)
	end
	say(o, "Preparing")
	VX.meshes_ready(ctx, warm)
	for _, e in VX.effects(ctx, warm) do
		VX.effect_ready(e.fxl, e.name)
	end
	local U = ui()
	local scope = o.scope or "selection"
	local single = #work == 1 and not work[1].plan.tiled
	if single then
		local w = work[1]
		local file = pick(o, "Export layer", `{VX.safe(w.f.file or w.f.name)}.{ext}`, ext)
		if not file then
			return { cancelled = true, warnings = {} }
		end
		say(o, "Exporting")
		local opts: any = { width = VX.span(w.plan.w, scale), height = VX.span(w.plan.h, scale), scale = scale, x = w.d.x or 0, y = w.d.y or 0, file = file }
		for k, v in enc do
			opts[k] = v
		end
		local ok, got = pcall(function()
			return await(U.render_canvas(w.d.draw, opts))
		end)
		if not ok then
			-- (an older zgx can't write the file itself: the picture back,
			-- which holds at most 8.4 MP)
			if not w.plan.fits_back then
				error(`{w.plan.w} x {w.plan.h} px needs a newer Zeron, or turn on tiles`, 0)
			end
			opts.file = nil
			local b64 = await(U.render_canvas(w.d.draw, opts))
			await(U.write_file(file, { base64 = b64 }))
		elseif type(got) == "string" then
			await(U.write_file(file, { base64 = got }))
		end
		return { file = file, note = VX.describe({ w.plan }), warnings = {}, left_out = off }
	end
	if not U.zip then
		error("This Zeron can't write a .zip: export one layer at a time", 0)
	end
	local zname = if #work == 1 then VX.safe(work[1].f.file or work[1].f.name) else "export"
	local file = pick(o, "Export layers", `{zname}.zip`, "zip")
	if not file then
		return { cancelled = true, warnings = {} }
	end
	local z = U.zip(file)
	local has_canvas = type(z.add_canvas) == "function"
	local name = VX.namer()
	local plans = {}
	for i, w in work do
		say(o, `Exporting {i} of {#work}`)
		local base = entry_base(w.f, scope)
		table.insert(plans, w.plan)
		if w.plan.tiled then
			if not has_canvas then
				error("Tiled export needs a newer Zeron", 0)
			end
			local folder = string.sub(name(base, "tiles"), 1, -7)
			VX.add_tiles(z, folder, w.d, scale, w.plan, fmt, o.quality)
		else
			local opts: any = { width = VX.span(w.plan.w, scale), height = VX.span(w.plan.h, scale), scale = scale, x = w.d.x or 0, y = w.d.y or 0 }
			for k, v in enc do
				opts[k] = v
			end
			if has_canvas then
				await(z:add_canvas(name(base, ext), w.d.draw, opts))
			elseif w.plan.fits_back then
				local b64 = await(U.render_canvas(w.d.draw, opts))
				await(z:add(name(base, ext), { base64 = b64 }))
			else
				error(`{w.f.name}: {w.plan.w} x {w.plan.h} px needs a newer Zeron`, 0)
			end
		end
	end
	await(z:close())
	return { file = file, note = VX.describe(plans), warnings = {}, left_out = off }
end

-- ── one entry for the inspector and the palette ─────────────────────────

-- Export with the saved choices (prefs) and any overrides.
function VX.run(ctx: any, o: any): any
	local fmt = string.upper(o.format or "PNG")
	if fmt == "PDF" then
		return VX.pdf(ctx, o)
	elseif fmt == "SVG" then
		return VX.svg(ctx, o)
	end
	return VX.raster(ctx, o)
end

-- Saved export choices for a design, shared by the inspector and the palette.
local prefs_states: { [string]: any } = {}
function VX.prefs(did: string): any
	local st: any = prefs_states[did]
	if st then
		return st
	end
	local U = ui()
	st = U.state(`vx.export.prefs.{did}`, table.clone(VX.DEFAULTS))
	prefs_states[did] = st
	U.task(function()
		local ok, got = pcall(VX.call, "vx_prefs", { did = did }, 10)
		if ok and type(got) == "table" then
			local merged = table.clone(VX.DEFAULTS)
			for k, v in got do
				merged[k] = v
			end
			st:set(merged)
		end
	end)
	return st
end

function VX.set_pref(did: string, key: string, value: any)
	local st: any = VX.prefs(did)
	local cur: any = st:peek()
	local now = table.clone(if type(cur) == "table" then cur else VX.DEFAULTS)
	now[key] = value
	st:set(now)
	ui().task(function()
		pcall(VX.call, "vx_prefs", { did = did, prefs = { [key] = value } }, 10)
	end)
end

return VX
