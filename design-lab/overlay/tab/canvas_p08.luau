--!strict
-- (design-lab p08) Board behaviour for shapes: what the polygon and icon
-- tools make, SVG markup pasted from the system clipboard, and the ellipse
-- arc handles. tab/canvas.luau calls in at a few places
-- (parity/p08_shapes_layout.py). The pure parts are covered by
-- tests/p08_shapes_test.luau.
--
--   P08.make(tool, w, h)        a new node for "polygon" or "icon", else nil
--   P08.icon_rect(d)            a click with the icon tool: 24 x 24 centred
--   P08.paste_svg(ctx)          true when the clipboard held SVG (handled)
--   P08.note_lab_copy()         the Lab copied layers (its clipboard is newer)
--   P08.arc_hit / arc_begin / arc_drag / arc_finish / arc_cancel / arc_draw
local ui = require("./pointer").ui
local Geom = require("./shape_geom_p08")

local M = {}

-- Lane 04's pixel snapping (tab/cam.luau, reports/camera.md section 3):
-- whole points when snapping is on, else hundredths. Whole points without it.
local cam_px: ((v: number) -> number)? = nil
local cam_tried = false
function M.px(v: number): number
	if not cam_tried then
		cam_tried = true
		-- wrapped in a function: a protected require given directly loses this module's folder
		local ok, Cam = pcall(function()
			return require("./cam")
		end)
		if ok and type(Cam) == "table" and type(Cam.px) == "function" then
			cam_px = Cam.px
		end
	end
	if cam_px then
		local ok, r = pcall(cam_px, v)
		if ok and type(r) == "number" then
			return r
		end
	end
	return math.floor(v + 0.5)
end

M.POLYGON_FILL = "#D9D9D9"
M.ICON = "lucide:heart"
M.ICON_COLOR = "#000000"

-- Tools ----------------------------------------------------------------------

function M.make(t: string, w: number, h: number): any
	if t == "polygon" then
		return { type = "polygon", name = "Polygon", width = w, height = h, polygonCount = 3, fill = M.POLYGON_FILL }
	elseif t == "icon" then
		local s = math.max(w, h)
		return { type = "icon", name = "heart", icon = M.ICON, width = s, height = s, fill = M.ICON_COLOR }
	end
	return nil
end

-- The box a click (no drag) of the icon tool makes: 24 x 24 about the press,
-- as the format's icon tool. Nil for other tools or a drag.
function M.icon_rect(t: string, moved: boolean, px: number, py: number): (number?, number?, number?, number?)
	if t ~= "icon" or moved then
		return nil, nil, nil, nil
	end
	return M.px(px - 12), M.px(py - 12), 24, 24
end

-- SVG paste ------------------------------------------------------------------

M.MAX_SVG = 8 * 1024 * 1024
local lab_copy_text: string? = nil

-- Whether `text` is SVG markup: an <svg> root after an optional BOM, XML
-- declaration, comments and DOCTYPE (the format's clipboard check).
function M.is_svg(text: any): boolean
	if type(text) ~= "string" or #text < 5 then
		return false
	end
	local t = string.sub(text, 1, 4096)
	t = string.gsub(t, "^\239\187\191", "")
	t = string.gsub(t, "^%s+", "")
	for _ = 1, 32 do
		if string.sub(t, 1, 2) == "<?" then
			local e = string.find(t, "?>", 3, true)
			if not e then
				return false
			end
			t = string.gsub(string.sub(t, e + 2), "^%s+", "")
		elseif string.sub(t, 1, 4) == "<!--" then
			local e = string.find(t, "-->", 5, true)
			if not e then
				return false
			end
			t = string.gsub(string.sub(t, e + 3), "^%s+", "")
		elseif string.lower(string.sub(t, 1, 9)) == "<!doctype" then
			local e = string.find(t, ">", 10, true)
			if not e then
				return false
			end
			t = string.gsub(string.sub(t, e + 1), "^%s+", "")
		else
			break
		end
	end
	return string.match(string.lower(string.sub(t, 1, 5)), "^<svg[%s>/]") ~= nil
end

local function read_clipboard(): string?
	local board = (ui :: any).clipboard
	if type(board) ~= "table" or type(board.read) ~= "function" then
		return nil
	end
	local ok, text = pcall(board.read)
	return if ok and type(text) == "string" then text else nil
end

-- Layers copied in a Lab carry this type beside their SVG text (lane 12):
-- they paste as those layers, never as an SVG of them.
M.LAB_CLIP = "application/x-design-lab-clip"
local function lab_clip_on_clipboard(): boolean
	local board = (ui :: any).clipboard
	if type(board) ~= "table" or type(board.read_type) ~= "function" then
		return false
	end
	local ok, v = pcall(board.read_type, M.LAB_CLIP)
	return ok and type(v) == "string" and v ~= ""
end

-- After the Lab copies layers: the system clipboard as it was then. A paste
-- of that same text is the Lab's layers, not the SVG copied before them.
function M.note_lab_copy()
	lab_copy_text = read_clipboard()
end

local force_once: any = false -- true, or the editor it was set for

-- Whether the clipboard holds SVG markup now (the menus' Paste SVG row).
function M.clipboard_svg(): boolean
	return M.is_svg(read_clipboard())
end

-- The next Ctrl+V takes the clipboard's SVG even if the Lab copied since
-- (the explicit Paste SVG action). `editor`: only that editor's Canvas.
function M.force_svg_once(editor: any?)
	force_once = if editor ~= nil then editor else true
end

-- Warnings for a toast body: the first few, without repeats.
function M.summary(warnings: { string }, max: number?): string?
	local out, seen = {}, {}
	for _, w in warnings do
		if type(w) == "string" and not seen[w] then
			seen[w] = true
			table.insert(out, (string.gsub(w, "^%l", string.upper)))
			if #out >= (max or 3) then
				break
			end
		end
	end
	if #out == 0 then
		return nil
	end
	local more = #warnings - #out
	local body = table.concat(out, ". ") .. "."
	return if more > 0 then `{body} {more} more.` else body
end

-- Where a pasted frame of w x h goes: into the selected frame (centred,
-- in its coordinates as `at` expects them: Canvas units), else at the centre
-- of the view.
function M.place(index: any, sel: { string }, view: any, size: any, w: number, h: number): (string, number, number)
	if #sel == 1 and not string.find(sel[1], "/", 1, true) then
		local n = index and index.by and index.by[sel[1]]
		if n and n.it and n.it.t == "frame" and n.it.box then
			local b = n.bounds or { n.it.box.x, n.it.box.y, n.it.box.w, n.it.box.h }
			local bx, by, bw, bh = b[1] or b.x or 0, b[2] or b.y or 0, b[3] or b.w or 0, b[4] or b.h or 0
			return sel[1], M.px(bx + (bw - w) / 2), M.px(by + (bh - h) / 2)
		end
	end
	if view and size and (size.w or 0) > 0 and (view.zoom or 0) > 0 then
		local cx = (size.w / 2 - view.x) / view.zoom
		local cy = (size.h / 2 - view.y) / view.zoom
		return "", M.px(cx - w / 2), M.px(cy - h / 2)
	end
	return "", 0, 0
end

export type PasteCtx = {
	source: any,
	selection: { string },
	index: any,
	view: any,
	size: any,
	select: ((ids: { string }) -> ())?,
	toast: (o: any) -> (),
	editor: any?, -- the Canvas's mounted editor (the Shell's ctx)
	text: string?, -- (tests) the clipboard's text
	convert: ((text: string) -> (any?, { string }))?, -- (tests) the converter
}

-- Ctrl+V priority across lanes. A focused Canvas takes Ctrl+V itself, so
-- the extensions' keys (lane 21 Figma layers, lane 12 Lab clips, files, SVG
-- and pictures) would never see it. The Canvas offers it to them first,
-- once: then SVG here, then the board's own paste. Keys that came through
-- the editor (`p08_ext`, set by the shell before its Ext.key) and keys sent
-- while the extensions run (`dispatching`) are not offered again.
--
-- Editors: every Design tab mounts a Shell with its own extension ctx, but
-- two tabs on one Design share one source (init.luau keeps one per Design),
-- so routing is by mounted editor, never by source. The Shell registers its
-- ctx here (released when it unmounts) and hands it to its Canvas as
-- `props.editor`; a Canvas offers Ctrl+V to its own editor's extensions.
-- Without an editor (an older Shell, tests) the source's only live editor
-- is used, and none when two are mounted.
local editors: { [any]: any } = setmetatable({}, { __mode = "k" }) :: any -- ctx -> source
local gone: { [any]: boolean } = setmetatable({}, { __mode = "k" }) :: any
local dispatching = false
local pending_import: { text: string, name: string?, editor: any? }? = nil

function M.set_ext_ctx(source: any, ctx: any): () -> ()
	if source ~= nil and ctx ~= nil then
		editors[ctx] = source
		gone[ctx] = nil
	end
	return function()
		M.release(ctx)
	end
end

-- The editor unmounted: it takes no more keys, and its pending SVG import or
-- forced paste is dropped (late callbacks then find it gone).
function M.release(ctx: any)
	if ctx == nil then
		return
	end
	editors[ctx] = nil
	gone[ctx] = true
	M.last_index = nil -- (it may be this editor's; an open board's next draw sets its own)
	if pending_import and pending_import.editor == ctx then
		pending_import = nil
	end
	if force_once == ctx then
		force_once = false
	end
end

-- False once the editor (a Shell's ctx) has unmounted.
function M.alive(ctx: any): boolean
	return ctx ~= nil and not gone[ctx]
end

-- The editor a Canvas's Ctrl+V belongs to.
function M.editor_of(source: any, editor: any?): any?
	if editor ~= nil then
		return if gone[editor] then nil else editor
	end
	local found, n = nil, 0
	for ctx, s in editors do
		if s == source then
			found = ctx
			n += 1
		end
	end
	return if n == 1 then found else nil
end

function M.ext_paste(source: any, k: any, hub: any?, editor: any?): boolean
	if dispatching or type(k) ~= "table" or k.p08_ext then
		return false
	end
	local ctx = M.editor_of(source, editor)
	if ctx == nil then
		return false
	end
	local Ext = hub
	if Ext == nil then
		local okr, mod = pcall(function()
			return require("./parity_ext")
		end)
		Ext = if okr then mod else nil
	end
	if type(Ext) ~= "table" or type(Ext.key) ~= "function" then
		return false
	end
	dispatching = true
	local ok, took = pcall(Ext.key, ctx, k)
	dispatching = false
	return ok and took == true
end

-- "Import SVG file": the file's text, taken by the next paste_svg (the
-- palette action then sends the Canvas Ctrl+V, so the import lands where a
-- paste would, with the Canvas's view and selection).
-- `editor`: the editor that asked; only its Canvas takes it. The caller sends
-- Ctrl+V to that Canvas at once and then calls clear_once, so nothing is
-- left for a later Ctrl+V elsewhere.
function M.import_once(text: string, name: string?, editor: any?)
	pending_import = { text = text, name = if name and name ~= "" then name else nil, editor = editor }
end

function M.clear_once()
	pending_import = nil
	force_once = false
end

local function owns(owner: any, editor: any?): boolean
	return owner == nil or owner == true or owner == editor
end

-- Ctrl+V: SVG markup on the clipboard becomes editable layers. Returns false
-- (the Lab's own paste goes on) when the clipboard holds no SVG, cannot be
-- read (no clipboard grant) or still holds what it held at the Lab's last copy.
function M.paste_svg(ctx: PasteCtx): boolean
	-- (an import or forced paste another editor asked for stays for it)
	local imp = pending_import
	if imp and owns(imp.editor, ctx.editor) then
		pending_import = nil
	else
		imp = nil
	end
	local forced = imp ~= nil
	if force_once ~= false and owns(force_once, ctx.editor) then
		forced = true
		force_once = false
	end
	local text = if imp then imp.text else (ctx.text or read_clipboard())
	local verb = if imp then "import" else "paste"
	local Verb = if imp then "Import" else "Paste"
	if imp and not M.is_svg(text) then
		ctx.toast({ icon = "alert", tone = "danger", title = "Not an SVG file", body = imp.name })
		return true
	end
	if not text or not M.is_svg(text) or (not forced and (text == lab_copy_text or (ctx.text == nil and lab_clip_on_clipboard()))) then
		return false
	end
	if #text > M.MAX_SVG then
		ctx.toast({ icon = "alert", tone = "danger", title = `SVG too large to {verb}`, body = "Open it with Designs > Open instead (up to 8 MiB)." })
		return true
	end
	local convert = ctx.convert or function(s: string): (any?, { string })
		return require("../engine/svg").fromSvg(s)
	end
	local ok, doc, warnings = pcall(convert, text)
	if not ok then
		ctx.toast({ icon = "alert", tone = "danger", title = `Couldn't {verb} SVG`, body = tostring(doc) })
		return true
	end
	warnings = warnings or {}
	local frame = type(doc) == "table" and type(doc.children) == "table" and doc.children[1] or nil
	if type(frame) ~= "table" then
		ctx.toast({ icon = "alert", tone = "danger", title = `Couldn't {verb} SVG`, body = M.summary(warnings, 1) or "The markup has nothing to draw." })
		return true
	end
	local w, h = tonumber(frame.width) or 100, tonumber(frame.height) or 100
	local parent, x, y = M.place(ctx.index, ctx.selection, ctx.view, ctx.size, w, h)
	frame.x, frame.y = nil, nil
	if imp and imp.name then
		frame.name = imp.name
	end
	local op: any = { op = "insert", node = frame, at = { x = x, y = y } }
	if parent ~= "" then
		op.parent = parent
	end
	ctx.source.edit({ op }, `{Verb} SVG`, {
		done = function(done_ok: boolean, res: any)
			if not done_ok then
				ctx.toast({ icon = "alert", tone = "danger", title = `Couldn't {verb} SVG`, body = tostring(res) })
				return
			end
			-- (a late answer for a closed editor selects nothing there)
			if ctx.select and M.alive(ctx.editor or true) and type(res) == "table" and type(res.ids) == "table" and #res.ids > 0 then
				ctx.select({ res.ids[1] })
			end
			local body = M.summary(warnings)
			if body then
				ctx.toast({ icon = "info", title = `{if imp then "Imported" else "Pasted"} SVG with {#warnings} {if #warnings == 1 then "change" else "changes"}`, body = body })
			end
		end,
	})
	return true
end

-- Ellipse arc handles -----------------------------------------------------------

M.HANDLE_R = 4.5
M.INSET = 12
M.HIT_R = 8
M.SEND_MS = 33

local arc_state = ui.state("design.p08.arc", nil :: any)
local hover_state = ui.state("design.p08.arc_hover", nil :: any)
M.arc_state = arc_state

local function apply(m: any, x: number, y: number): (number, number)
	return m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f
end
M.apply = apply

local function invert(m: any, x: number, y: number): (number?, number?)
	local det = m.a * m.d - m.b * m.c
	if math.abs(det) < 1e-12 then
		return nil, nil
	end
	local dx, dy = x - m.e, y - m.f
	return (m.d * dx - m.c * dy) / det, (-m.b * dx + m.a * dy) / det
end
M.invert = invert

-- The selected ellipse whose handles show: one ellipse selected, outside an
-- instance, at least 16 view pixels wide and high.
-- The latest index a board drew, for an editor without a Canvas of its own.
M.last_index = nil :: any
-- This editor's own index (palette checks read node types from it).
function M.index_of(ctx: any): any
	local api = ctx and ctx.api and ctx.api()
	local own = api and api.index and api.index:peek()
	return own or M.last_index
end

function M.arc_target(index: any, sel: { string }, view: any): any
	if index then
		M.last_index = index
	end
	if #sel ~= 1 or not index or not index.by or not view then
		return nil
	end
	local n = index.by[sel[1]]
	if not n or not n.it or n.it.t ~= "ellipse" or not n.m or not n.it.box then
		return nil
	end
	if string.find(sel[1], "/", 1, true) then
		return nil
	end
	local w, h = n.it.box.w, n.it.box.h
	if w * view.zoom < 16 or h * view.zoom < 16 then
		return nil
	end
	return n
end

local function shape_arc(n: any): Geom.Arc
	local sh = n.it.shape or {}
	return { start = sh.start or 0, sweep = sh.sweep or 360, inner = sh.inner or 0 }
end

local function same_arc(a: Geom.Arc, b: Geom.Arc): boolean
	return math.abs(Geom.wrap360(a.start) - Geom.wrap360(b.start)) < 0.02
		and math.abs(a.sweep - b.sweep) < 0.02
		and math.abs(a.inner - b.inner) < 0.0002
end
M.same_arc = same_arc

-- The arc a drag shows for `n`: the dragged one, kept after the drop until
-- the board's scene has it (no jump back while the edit lands).
local function live_arc(st: any, n: any): Geom.Arc?
	if not st or st.id ~= n.it.id then
		return nil
	end
	if st.done and same_arc(shape_arc(n), st.arc) then
		return nil
	end
	return st.arc
end

local function arc_now(n: any): Geom.Arc
	return live_arc(arc_state:peek(), n) or shape_arc(n)
end

-- Handles in view (panel) points: { part = { x, y } }.
function M.arc_points(n: any, view: any, arc: Geom.Arc?): { [string]: { number } }
	local a = arc or arc_now(n)
	local local_pts = Geom.arc_handles(n.it.box.w, n.it.box.h, a)
	local out = {}
	for part, q in local_pts do
		local cx, cy = apply(n.m, q[1], q[2])
		out[part] = { view.x + cx * view.zoom, view.y + cy * view.zoom }
	end
	-- (the sweep handle sits a little inside the outline, clear of the
	-- resize handles on it)
	local ox, oy = apply(n.m, n.it.box.w / 2, n.it.box.h / 2)
	ox, oy = view.x + ox * view.zoom, view.y + oy * view.zoom
	local q = out.sweep
	local dx, dy = q[1] - ox, q[2] - oy
	local len = math.sqrt(dx * dx + dy * dy)
	if len > 1e-6 then
		local pull = math.min(M.INSET, len * 0.25)
		out.sweep = { q[1] - dx / len * pull, q[2] - dy / len * pull }
	end
	return out
end

-- The handle under view point (lx, ly), and its node.
function M.arc_hit(index: any, sel: { string }, view: any, lx: number, ly: number): (string?, any)
	local n = M.arc_target(index, sel, view)
	if not n then
		return nil, nil
	end
	local best, gap = nil, M.HIT_R * M.HIT_R
	local pts = M.arc_points(n, view)
	-- (later parts win ties: the sweep handle sits over the start at 0)
	for _, part in { "ratio", "start", "sweep" } do
		local q = pts[part]
		local d = (q[1] - lx) ^ 2 + (q[2] - ly) ^ 2
		if d <= gap then
			best, gap = part, d
		end
	end
	return best, if best then n else nil
end

function M.arc_hover(part: string?)
	if hover_state:peek() ~= part then
		hover_state:set(part)
	end
end

function M.arc_begin(d: any, n: any, part: string)
	local a = arc_now(n)
	d.arc = { id = n.it.id, part = part, m = n.m, w = n.it.box.w, h = n.it.box.h, start = a, now = a, sent_at = -1, sent = nil, sends = 0 }
	arc_state:set({ id = n.it.id, part = part, arc = a })
end

local function send(d: any, source: any, final: boolean)
	local a = d.arc
	local patch = Geom.arc_patch(a.now)
	local key = `{patch.startAngle}|{patch.sweepAngle}|{patch.innerRadius}`
	if key == a.sent then
		return
	end
	local now = os.clock() * 1000
	if not final and a.sent_at >= 0 and now - a.sent_at < M.SEND_MS then
		return
	end
	a.sent, a.sent_at = key, now
	a.sends += 1
	-- (the first send opens the undo step, the rest join it)
	source.edit({ { op = "update", id = a.id, props = patch } }, "Edit arc", { join = a.sends > 1 })
end

-- (cx, cy): the pointer in Canvas units. Shift snaps.
function M.arc_drag(d: any, cx: number, cy: number, mods: any, source: any)
	local a = d.arc
	if not a then
		return
	end
	local lx, ly = invert(a.m, cx, cy)
	if not lx or not ly then
		return
	end
	a.now = Geom.arc_drag(a.part, a.now, a.w, a.h, lx, ly, mods and mods.shift)
	arc_state:set({ id = a.id, part = a.part, arc = a.now })
	send(d, source, false)
end

function M.arc_finish(d: any, source: any)
	local a = d.arc
	if a and d.moved then
		send(d, source, true)
		arc_state:set({ id = a.id, part = a.part, arc = a.now, done = true })
	else
		arc_state:set(nil)
	end
end

function M.arc_cancel()
	if arc_state:peek() ~= nil then
		arc_state:set(nil)
	end
end

-- The handles over the selected ellipse (the overlay canvas, panel points).
-- `L`: the look (accent, panel colours). Nothing while `busy` (another drag
-- shows, a text is being edited).
function M.arc_draw(c: any, index: any, sel: { string }, view: any, L: any, busy: boolean)
	local st = arc_state:get()
	local hot = hover_state:get()
	local n = M.arc_target(index, sel, view)
	if not n then
		return
	end
	local a = live_arc(st, n)
	local dragging = st ~= nil and not st.done and a ~= nil
	if busy and not dragging then
		return
	end
	if not dragging then
		st = nil
	end
	local pts = M.arc_points(n, view, a)
	local accent = L.accent or "#0D99FF"
	local fill = L.panel_solid or L.card or "#FFFFFF"
	-- (while dragging: the arc's middle ray for the ratio handle)
	if st and st.part == "ratio" then
		local arc = st.arc
		local x0, y0 = apply(n.m, n.it.box.w / 2, n.it.box.h / 2)
		local ex, ey = Geom.arc_point(n.it.box.w, n.it.box.h, arc.start + arc.sweep / 2, 1)
		local x1, y1 = apply(n.m, ex, ey)
		c:stroke(ui.path():move(view.x + x0 * view.zoom, view.y + y0 * view.zoom):line(view.x + x1 * view.zoom, view.y + y1 * view.zoom), accent, 1)
	end
	for _, part in { "ratio", "start", "sweep" } do
		local q = pts[part]
		local r = if hot == part or (st and st.part == part) then M.HANDLE_R + 1 else M.HANDLE_R
		local p = ui.path():ellipse(q[1] - r, q[2] - r, 2 * r, 2 * r)
		c:fill(p, if part == "sweep" then accent else fill)
		c:stroke(p, accent, 1.5)
	end
end

return M
