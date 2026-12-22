"""Screens' names and agents at work move with the board (tab/canvas.luau, tab/agent_fx.luau).

Run on the integrated Luau after speed_patch, before the id rename:
``integrate(root, patch)`` with build.py's ``patch``.

A retained canvas view bakes text into raster tiles. Draw these overlays on
a dedicated canvas in screen points so ZGX can reuse native glyphs. The
projection uses the camera directly and batches the text after geometry.

- draws those marks with rectangles, straight lines and text only: no curve,
  ellipse or dash (the busy glyph was an ellipse and a cubic), a turned
  outline four lines.
- makes the badge compact: 18 high, bottom 6 above the frame, its right end
  before agent_fx's working dots, text placed by its measured height with the
  options it is drawn with (top baseline), the chat's name cut to the room
  left after the Screen's name, then "In progress" alone, then the glyph.
- keeps Screens' names steady through a zoom: 12 px in the strong text
  colour, widths measured once in screen pixels and cached, a cut name fitted
  to room rounded down to 24 px (it changes in steps, not every frame), no
  name on a Screen under 32 px wide or with another Screen in the 20 px band
  above it (gaps kept per index), and a press picks a Screen by its name only
  where and as wide as the name was drawn (LABELS, in label_at).
- while the view moves (and 180 ms after), agent_fx's working dots and its
  transient units are not mounted: those are placed by script per pan step.

Gesture handlers, comments elsewhere, shaders and agent_fx's animations are
left as they are. Tests: tests/frame_marks_test.luau, tests/frame_patch_test.py.
"""

MARK = "-- (design-lab frame) "

MODULE = r'''--!strict
-- (design-lab frame) Screens' names and agents at work (outline and status
-- badge), laid out in world coordinates. project_marks converts back to
-- screen points to keep text independent of the document tile density.
-- Pure (no `ui`): tests/frame_marks_test.luau draws it on a fake canvas.

local M = {}

M.DOTS_W = 33 -- agent_fx.luau's working dots, right of the badge
M.BADGE_H = 18
M.GAP = 6 -- badge to dots, badge bottom to the frame's top edge
M.TITLE_GAP = 10 -- a Screen's name to the badge, at least
M.SETTLE_MS = 180 -- the view still this long: no longer moving
M.SEP = " · "
M.BUSY = "In progress"

-- `text` cut on a character boundary, with "…", to at most `max_w` wide;
-- nil when not even one character fits.
function M.cut(text: string, max_w: number, measure: (string) -> number): string?
	if measure(text) <= max_w then
		return text
	end
	local n = utf8.len(text) or #text
	local function head(k: number): string
		return string.sub(text, 1, (utf8.offset(text, k + 1) or (#text + 1)) - 1) .. "…"
	end
	local lo, hi = 0, n - 1
	while lo < hi do
		local mid = (lo + hi + 1) // 2
		if measure(head(mid)) <= max_w then
			lo = mid
		else
			hi = mid - 1
		end
	end
	if lo == 0 then
		return nil
	end
	return head(lo)
end

local function alpha(c: string, a: string): string
	return string.sub(c, 1, 7) .. a
end

-- A box's outline `t` wide centred on its edges, as a stroke is: four
-- rectangles when upright, four lines when turned.
local function outline(c: any, o: any, m: any, w: number, h: number, color: string, width: number, fill: string?)
	local t = width / o.zoom
	local apply = o.apply
	local upright: any = o.upright
	local up = (type(upright) == "function" and (upright :: any)(m)) or (math.abs(m.b) < 1e-9 and math.abs(m.c) < 1e-9)
	if up then
		local x0, y0 = apply(m, 0, 0)
		local x1, y1 = apply(m, w, h)
		local ax, ay, bx, by = math.min(x0, x1), math.min(y0, y1), math.max(x0, x1), math.max(y0, y1)
		local bw, bh = bx - ax, by - ay
		if fill then
			c:rect(ax, ay, bw, bh, fill)
		end
		c:rect(ax - t / 2, ay - t / 2, bw + t, t, color)
		c:rect(ax - t / 2, by - t / 2, bw + t, t, color)
		c:rect(ax - t / 2, ay + t / 2, t, math.max(0, bh - t), color)
		c:rect(bx - t / 2, ay + t / 2, t, math.max(0, bh - t), color)
		return
	end
	local pts = {}
	for _, q in { { 0, 0 }, { w, 0 }, { w, h }, { 0, h } } do
		local x, y = apply(m, q[1], q[2])
		table.insert(pts, { x, y })
	end
	for k = 1, 4 do
		local a, b = pts[k], pts[k % 4 + 1]
		c:line(a[1], a[2], b[1], b[2], color, t)
	end
end

-- 12 points: a frame's "#", four lines.
local function glyph_frame(c: any, gx: number, gy: number, k: number, color: string)
	c:line(gx + 1 * k, gy + 3.5 * k, gx + 11 * k, gy + 3.5 * k, color, k)
	c:line(gx + 1 * k, gy + 8.5 * k, gx + 11 * k, gy + 8.5 * k, color, k)
	c:line(gx + 3.5 * k, gy + 1 * k, gx + 3.5 * k, gy + 11 * k, color, k)
	c:line(gx + 8.5 * k, gy + 1 * k, gx + 8.5 * k, gy + 11 * k, color, k)
end

-- 11 points wide: an agent at work, three squares (the middle one full).
local function glyph_busy(c: any, gx: number, cy: number, k: number, color: string)
	local s = 3 * k
	for j = 0, 2 do
		c:rect(gx + j * 4 * k, cy - s / 2, s, s, if j == 1 then color else alpha(color, "8c"))
	end
end
M.GLYPH_W = 11

-- Screens' names keep one size on screen (12 px), so their widths are
-- measured once, in screen pixels, and kept: a zoom measures nothing new.
M.TITLE_SIZE = 12
M.TITLE_LEAD = 18 -- the "#" and its gap, before the name (px)
M.TITLE_BAND = 20 -- the band above a Screen its name takes (px)
M.TITLE_MIN_W = 32 -- a Screen narrower than this on screen shows no name (px)
M.TITLE_STEP = 24 -- a cut name is fitted to room rounded down to this (px)
local CACHE_MAX = 8192

local widths: { [string]: number } = {}
local nwidths = 0
local cuts: { [string]: any } = {}
local ncuts = 0

local function px_width(c: any, s: string, mo: any): number
	local key = `{mo.font}|{mo.weight}|{mo.size}|{s}`
	local w = widths[key]
	if w then
		return w
	end
	local mw = c:measure_text(s, mo)
	if nwidths >= CACHE_MAX then
		table.clear(widths)
		nwidths = 0
	end
	widths[key] = mw
	nwidths += 1
	return mw
end

-- `name` as shown in `room` px: whole when it fits, else cut to the room
-- rounded down to TITLE_STEP (the cut moves in steps, not every zoom frame),
-- nil when not one character fits (the "#" alone).
function M.fit_title(c: any, name: string, room: number, mo: any): string?
	if name == "" then
		return nil
	end
	if px_width(c, name, mo) <= room then
		return name
	end
	local q = math.floor(room / M.TITLE_STEP) * M.TITLE_STEP
	if q <= 0 then
		return nil
	end
	local key = `{mo.font}|{mo.weight}|{mo.size}|{q}|{name}`
	local hit = cuts[key]
	if hit == nil then
		hit = M.cut(name, q, function(s: string): number
			return px_width(c, s, mo)
		end) or false
		if ncuts >= CACHE_MAX then
			table.clear(cuts)
			ncuts = 0
		end
		cuts[key] = hit
		ncuts += 1
	end
	return hit or nil
end

-- For each top-level Screen, the Canvas-unit gap to the nearest Screen
-- wholly above it that overlaps it sideways (none: no entry). Kept per index
-- (a new index each edit), so a zoom only compares gap * zoom to the band.
local gaps_of: { [any]: any } = setmetatable({}, { __mode = "k" }) :: any
local COL = 512
local WIDE = 32
function M.gaps(i: any): { [string]: number }
	local g = gaps_of[i]
	if g then
		return g
	end
	g = {}
	local list, cols, wide = {}, {}, {}
	for _, id in i.kids[""] or {} do
		local n = i.by[id]
		if n and n.it.t == "frame" and n.bounds then
			local b = n.bounds
			table.insert(list, { id, b })
			local c0, c1 = math.floor(b[1] / COL), math.floor((b[1] + b[3]) / COL)
			if c1 - c0 > WIDE then
				table.insert(wide, #list)
			else
				for cx = c0, c1 do
					local col = cols[cx]
					if not col then
						col = {}
						cols[cx] = col
					end
					table.insert(col, #list)
				end
			end
		end
	end
	for ai, a in list do
		local b = a[2]
		local x0, x1, y0 = b[1], b[1] + b[3], b[2]
		local best = math.huge
		local function see(bi: number)
			if bi == ai then
				return
			end
			local o = list[bi][2]
			local bottom = o[2] + o[4]
			if bottom <= y0 and o[1] < x1 and o[1] + o[3] > x0 and y0 - bottom < best then
				best = y0 - bottom
			end
		end
		local c0, c1 = math.floor(x0 / COL), math.floor(x1 / COL)
		if c1 - c0 > WIDE then
			for bi = 1, #list do
				see(bi)
			end
		else
			for cx = c0, c1 do
				for _, bi in cols[cx] or {} do
					see(bi)
				end
			end
			for _, bi in wide do
				see(bi)
			end
		end
		if best < math.huge then
			g[a[1]] = best
		end
	end
	gaps_of[i] = g
	return g
end

-- The width (px from the Screen's left edge) a press on its name picks it
-- in, from the last drawing: false when the name isn't drawn; never drawn
-- yet, the old estimate.
function M.hit_w(hits: any, n: any, frame_px: number): number?
	local h = hits and hits[n.id]
	if h ~= nil then
		return h or nil
	end
	if frame_px < 24 then
		return nil
	end
	return math.min(frame_px, 8 + 6.5 * #(n.it.name or ""))
end

-- A top-level frame's name over its top left; returns its right end (Canvas
-- units) for an agent's badge, nil when none is needed. Hidden when the
-- Screen is narrow on screen or another Screen sits in the band above it
-- (its name would print over that one); `live` (a dragged box) skips that.
local function title(c: any, o: any, id: string, n: any, b: { number }, live: boolean): number?
	local zoom = o.zoom
	local k = 1 / zoom
	local w = b[3] * zoom
	local hits = o.hits
	-- The title occupies a thin band above the frame. Cull before
	-- measuring, fitting and emitting the glyph. A badge uses its end too.
	local clip = o.titleClip
	if w < M.TITLE_MIN_W or (clip and (b[1] > clip[3] or b[1]+b[3] < clip[1]
		or b[2] < clip[2] or b[2] > clip[4])) then
		if hits then
			hits[id] = false
		end
		return nil
	end
	if not live then
		local gap = M.gaps(o.ix)[id]
		if gap and gap * zoom < M.TITLE_BAND then
			if hits then
				hits[id] = false
			end
			return nil
		end
	end
	local L = o.look
	-- (the name in the strong text colour; state shows in the "#" and colour)
	local icon, color = L.name, L.name_hover
	if o.sel[id] then
		icon, color = L.accent, L.accent_fg
	elseif n.it.comp then
		icon, color = L.component, L.component
	elseif n.it.wip then
		icon, color = L.agent, L.agent_text
	elseif o.hover == id then
		icon = L.name_hover
	end
	local mo = { size = M.TITLE_SIZE, weight = 500, font = o.font }
	local shown = M.fit_title(c, n.it.name or "", w - M.TITLE_LEAD - 4, mo)
	local x0, y0 = b[1], b[2]
	glyph_frame(c, x0, y0 - 19 * k, k, icon)
	local tw = 0
	if shown then
		tw = px_width(c, shown, mo)
		c:text(shown, x0 + M.TITLE_LEAD * k, y0 - 6 * k,
			{ size = M.TITLE_SIZE * k, weight = 500, font = o.font, color = color, baseline = "bottom" })
	end
	local right = M.TITLE_LEAD + tw
	if hits then
		hits[id] = math.min(w, right + 4)
	end
	if not n.it.wip then
		return nil
	end
	return x0 + right * k
end

-- The status badge over node `n`'s top right, before the working dots,
-- right of `min_x` (a Screen's name). Returns its box, nil when none fits.
function M.badge(c: any, o: any, n: any, b: { number }, min_x: number?): { number }?
	local k = 1 / o.zoom
	local L = o.look
	local right = b[1] + b[3] - (M.DOTS_W + M.GAP) * k
	local avail = right - math.max(b[1], min_x or b[1])
	local opts = { size = 12 * k, weight = 600, font = o.font, color = L.on_accent, baseline = "top" }
	local function measure(s: string): number
		local tw = c:measure_text(s, opts)
		return tw
	end
	local pad, lead = 7 * k, (M.GLYPH_W + 5) * k
	local room = avail - 2 * pad - lead
	local who_of: any = o.who
	local who = if type(who_of) == "function" then (who_of :: any)(n) else nil
	local text: string? = nil
	if type(who) == "string" and who ~= "" then
		local short = M.cut(who, room - measure(M.SEP .. M.BUSY), measure)
		if short and (short == who or (utf8.len(short) or 0) >= 5) then
			text = short .. M.SEP .. M.BUSY
		end
	end
	if not text and measure(M.BUSY) <= room then
		text = M.BUSY
	end
	local bw = if text then 2 * pad + lead + measure(text) else 2 * pad + M.GLYPH_W * k
	if bw > avail then
		return nil
	end
	local hh = M.BADGE_H * k
	local top = b[2] - (M.GAP + M.BADGE_H) * k
	local left = right - bw
	c:rect(left, top, bw, hh, L.agent, 5 * k)
	glyph_busy(c, left + pad, top + hh / 2, k, L.on_accent)
	if text then
		local _, th = c:measure_text(text, opts)
		c:text(text, left + pad + lead, top + (hh - th) / 2, opts)
	end
	return { left, top, bw, hh }
end

-- o = { zoom, ix, wip_ids, sel: {[id]: true}, hover, boxes?, look, font,
--       apply, upright?, who?, hits? (id -> name's hit width px, or false) }
function M.draw(c: any, o: any)
	if type(o.zoom) ~= "number" or o.zoom <= 0 then
		return
	end
	local i = o.ix
	local L = o.look
	local ends: { [string]: number } = {}
	local function belongs(id: string): boolean
		return o.selectedOnly == nil or (o.sel[id] == true) == o.selectedOnly
	end
	for _, id in i.kids[""] or {} do
		if not belongs(id) then continue end
		local n = i.by[id]
		if n and n.it.t == "frame" then
			local live = o.boxes and o.boxes[id]
			local r = title(c, o, id, n, if live then live.bounds else n.bounds, live ~= nil)
			if r then
				ends[id] = r
			end
		end
	end
	for _, id in o.wip_ids do
		if not belongs(id) then continue end
		local n = i.by[id]
		if n and n.it.wip then
			outline(c, o, n.m, n.it.box.w, n.it.box.h, L.agent, 1.5, L.agent_soft)
			local e = ends[id]
			M.badge(c, o, n, n.bounds, if e then e + M.TITLE_GAP / o.zoom else nil)
		end
	end
end

return M
'''

CANVAS = [
    ('local AgentFx = require("./agent_fx")\n',
     'local AgentFx = require("./agent_fx")\nlocal FrameMarks = require("./frame_marks")\n'),
    ("\tlocal reduce_fx = AgentFx.reduced\n",
     "\tlocal reduce_fx = AgentFx.reduced\n"
     "\tlocal project_marks = require(\"./project_marks\")\n"
     "\tlocal frame_moving = ui.use_state(false)\n"
     "\tlocal frame_seen = false\n"
     "\tui.effect(function()\n"
     "\t\tlocal v = view:get()\n"
     "\t\tif not v then\n\t\t\treturn\n\t\tend\n"
     "\t\tif not frame_seen then\n\t\t\tframe_seen = true\n\t\t\treturn\n\t\tend\n"
     "\t\tif not frame_moving:peek() then\n\t\t\tframe_moving:set(true)\n\t\tend\n"
     "\t\t-- (the run's timer goes when the next pan step runs it again)\n"
     "\t\tui.after(FrameMarks.SETTLE_MS, function()\n\t\t\tframe_moving:set(false)\n\t\tend)\n"
     "\tend)\n"),
    # (the frame glyph and the busy glyph, an ellipse and a cubic, go with them)
    (("\t\tlocal function glyph_frame(", "\t\tlocal function glyph_spark("), ""),
    (("\t\tlocal function glyph_busy(", "\t\t-- Flashes.\n"),
     "\t\t" + MARK + "Screens' names and agents at work: frame_marks.luau,\n"
     "\t\t-- on the frames' canvas under the board's view.\n"),
    ("reduce = reduce_fx })",
     "reduce = reduce_fx, moving = frame_moving }),\n"
     "\t\t" + MARK + "Screens' names, agents' outlines and badges, in Canvas\n"
     "\t\t-- units under the board's view: a pan moves them with the board.\n"
     "\t\tframe_labels(false), frame_labels(true)"),
    ("return ui.overlay(with_aux({",
     "\t-- Only selected labels follow drag positions. Keep the rest recorded.\n"
     "\tlocal function frame_labels(selectedOnly: boolean)\n"
     "\t\treturn ui.canvas {\n"
     "\t\t\tid = if selectedOnly then `design-focus-{tab_id}` else `design-frames-{tab_id}`,\n"
     "\t\t\tw_full = true,\n\t\t\th_full = true,\n\t\t\tabsolute = true,\n\t\t\tleft = 0,\n\t\t\ttop = 0,\n"
     "\t\t\tpointer_events = \"none\",\n"
     "\t\t\tdraw = function(c: Canvas, _w: number, _h: number)\n"
     "\t\t\t\tlocal camera = view:get()\n"
     "\t\t\t\tif not camera then return end\n"
     "\t\t\t\tlocal i = ix:get()\n"
     "\t\t\t\tlocal sel = {}\n"
     "\t\t\t\tfor _, id in selection:get() or {} do\n\t\t\t\t\tsel[id] = true\n\t\t\t\tend\n"
     "\t\t\t\tlocal sh = if selectedOnly then shown:get() else nil\n"
     "\t\t\t\tproject_marks(c, camera, _w, _h, FrameMarks, {\n"
     "\t\t\t\t\tzoom = camera.zoom,\n"
     "\t\t\t\t\tix = i,\n"
     "\t\t\t\t\twip_ids = Draw.speed.wip_ids(i),\n"
     "\t\t\t\t\tsel = sel, selectedOnly = selectedOnly,\n"
     "\t\t\t\t\thover = hover:get(),\n"
     "\t\t\t\t\tboxes = sh and sh.boxes,\n"
     "\t\t\t\t\tlook = look(),\n"
     "\t\t\t\t\tfont = Look.UI,\n"
     "\t\t\t\t\tapply = Draw.apply,\n"
     "\t\t\t\t\tupright = Draw.upright,\n"
     "\t\t\t\t\twho = function(n: any): string?\n"
     "\t\t\t\t\t\tlocal title_of: any = (source :: any).chat_title\n"
     "\t\t\t\t\t\treturn if n.it.by and type(title_of) == \"function\" then (title_of :: any)(n.it.by) else nil\n"
     "\t\t\t\t\tend,\n"
     "\t\t\t\t})\n"
     "\t\t\tend,\n"
     "\t\t}\n\tend\n\treturn ui.overlay(with_aux({"),
]

# A press on a Screen's name picks it where the name is drawn, as wide as
# drawn, and nowhere when it isn't (narrow, or another Screen above it).
# Applies after CANVAS.
LABELS = [
    ("\t-- A Screen's name above it (where a press picks the Screen).\n"
     "\tlocal function label_at(",
     "\t" + MARK + "each Screen's name as last drawn: its hit width (px), or\n"
     "\t-- false when it isn't drawn (frame_marks.luau writes it).\n"
     "\tlocal frame_hits: { [string]: any } = {}\n"
     "\t-- A Screen's name above it (where a press picks the Screen).\n"
     "\tlocal function label_at("),
    ("\t\t\t\tif r and r[3] >= 24 then\n"
     "\t\t\t\t\tlocal w = math.min(r[3], 8 + 6.5 * #(n.it.name or \"\"))\n",
     "\t\t\t\tlocal w = if r then FrameMarks.hit_w(frame_hits, n, r[3]) else nil\n"
     "\t\t\t\tif r and w then\n"),
    ("\t\t\t\t\tsel = sel, selectedOnly = selectedOnly,\n",
     "\t\t\t\t\tsel = sel, selectedOnly = selectedOnly,\n"
     "\t\t\t\t\thits = frame_hits,\n"),
]

AGENT_FX = [
    ("\t\tif not v or #list == 0 then\n\t\t\tmounted = {}",
     "\t\t" + MARK + "none while the view moves: each is placed by script\n"
     "\t\tif not v or #list == 0 or (o.moving and o.moving:get()) then\n\t\t\tmounted = {}"),
    ("\t\tif not v then\n\t\t\treturn { list = out, at = at }\n\t\tend\n\t\tfor _, id in ids do",
     "\t\tif not v or (o.moving and o.moving:get()) then\n\t\t\treturn { list = out, at = at }\n\t\tend\n\t\tfor _, id in ids do"),
]


def integrate(root, patch):
    canvas = (root / "tab/canvas.luau").read_text()
    if "Draw.speed.wip_ids(i)" not in canvas:
        raise ValueError("frame_patch runs after speed_patch")
    (root / "tab/frame_marks.luau").write_text(MODULE)
    patch(root, "tab/canvas", CANVAS)
    patch(root, "tab/canvas", LABELS)
    patch(root, "tab/agent_fx", AGENT_FX)


if __name__ == "__main__":
    import sys
    if sys.argv[1:] == ["--module"]:
        sys.stdout.write(MODULE)
    else:
        sys.exit("usage: frame_patch.py --module  (prints tab/frame_marks.luau)")
