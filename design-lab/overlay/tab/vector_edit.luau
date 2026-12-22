--!nonstrict
-- (design-lab vector pen, lane 07) Point editing and the Bézier pen on the
-- board, as the format's vector mode: Enter or a double-click edits a path's (or a
-- shape's) points; P draws, V selects points, X cuts.
--
-- Select points: click, Shift+click, drag a marquee; drag points, segments
-- or handles (Shift: straight or 45°); Alt+drag a handle breaks its
-- symmetry, Ctrl+drag pulls symmetric handles out of a point; double-click
-- a point toggles smooth and corner; Ctrl+drag a segment bends it (Alt too:
-- its neighbours stay), Ctrl+double-click straightens it, a double-click
-- selects its connected points; Alt+click a segment inserts a point;
-- Alt+drag points drags off a copy. Delete removes handles, segments or
-- points; Ctrl+A, Ctrl+D, Ctrl+J (join), arrows nudge (Shift 10).
-- The pen: click adds a corner, drag pulls symmetric handles (Alt: only the
-- outgoing one), Shift keeps 45°, the first point closes, Backspace or
-- Ctrl+Z takes the last point back, Enter or Esc finishes.
--
-- Each gesture is one `vector` edit (engine/vector_op.luau): one undo step,
-- shown live (`shapes` beside the root, tab/draw.luau) before it lands.
-- The canvas makes one controller (`M.new(env)`) and hands it its pointer,
-- keys and overlay (design-lab/parity/p07_vector_pen.py).

local V = require("./vector_path")

local M = {}

-- Live controllers (one a canvas) and the one editing, for the inspector.
M.ctls = setmetatable({}, { __mode = "k" }) :: { [any]: boolean }
M.active = nil :: any

local HIT_PT = 7 -- px
local HIT_SEG = 5
local DOUBLE_MS = 400
local NUDGE_MS = 300

local function key_of(ci: number, i: number): string
	return `{ci}:{i}`
end
local function split_key(k: string): (number, number)
	local a, b = string.match(k, "^(%d+):(%d+)")
	return tonumber(a) :: number, tonumber(b) :: number
end
local function count(set: { [string]: boolean }): number
	local n = 0
	for _ in set do
		n += 1
	end
	return n
end
local function first_key(set: { [string]: boolean }): string?
	local best: string? = nil
	for k in set do
		if best == nil or k < best then
			best = k
		end
	end
	return best
end

local function compose(b: any, a: any): any
	return {
		a = b.a * a.a + b.c * a.b,
		b = b.b * a.a + b.d * a.b,
		c = b.a * a.c + b.c * a.d,
		d = b.b * a.c + b.d * a.d,
		e = b.a * a.e + b.c * a.f + b.e,
		f = b.b * a.e + b.d * a.f + b.f,
	}
end
local function invert(m: any): any
	local det = m.a * m.d - m.b * m.c
	if math.abs(det) < 1e-12 then
		return { a = 1, b = 0, c = 0, d = 1, e = -m.e, f = -m.f }
	end
	local ia, ib, ic, id = m.d / det, -m.b / det, -m.c / det, m.a / det
	return { a = ia, b = ib, c = ic, d = id, e = -(ia * m.e + ic * m.f), f = -(ib * m.e + id * m.f) }
end
local function ap(m: any, x: number, y: number): (number, number)
	return m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f
end
local IDENT = { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }
M.compose, M.invert, M.ap = compose, invert, ap

-- A layer's own linear map (box → parent) without its flips, as the board
-- draws it: its map after its parent's undone. Rotation alone in the Lab's
-- model, but whatever else a map carries (a skew, a scale) is kept, so a
-- refit moves the box by the right amount under it too. nil when unknown.
function M.own_lin(n: any, parent: any?, fx: boolean?, fy: boolean?): { number }?
	if type(n) ~= "table" then
		return nil
	end
	local m = n.m or { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }
	local pm = (parent and parent.m) or { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }
	local det = pm.a * pm.d - pm.b * pm.c
	if math.abs(det) < 1e-12 then
		return nil
	end
	local l = compose(invert(pm), m)
	local sx, sy = if fx then -1 else 1, if fy then -1 else 1
	local out = { l.a * sx, l.b * sx, l.c * sy, l.d * sy }
	for _, v in out do
		if v ~= v or math.abs(v) == math.huge then
			return nil
		end
	end
	if math.abs(out[1] * out[4] - out[2] * out[3]) < 1e-12 then
		return nil
	end
	return out
end

-- Lane 04's camera hooks when it is in the build (Cam.px: whole points
-- with pixel snapping on, else hundredths; Cam.snap_objects: the snapping
-- preference). Without it anchors keep their fractions and snapping is on.
-- (required inside a closure: a bare require passed to pcall loses the
-- module's relative context in Zeron)
local Cam: any = nil
do
	local ok, m = pcall(function(): any
		return require("./cam")
	end)
	if ok and type(m) == "table" then
		Cam = m
	end
end
function M.set_cam(c: any)
	Cam = c
end
-- An anchor's Canvas coordinate rounded per the pixel preference. Handles
-- never go through this: their fractions are the curve.
local function px(v: number): number
	if Cam and type(Cam.px) == "function" then
		local ok, r = pcall(Cam.px, v)
		if ok and type(r) == "number" and r == r then
			return r
		end
	end
	return v
end
M.px = px
local function snapping(): boolean
	if Cam and type(Cam.snap_objects) == "function" then
		local ok, r = pcall(Cam.snap_objects)
		return not ok or r ~= false
	end
	return true
end

-- "#rrggbb" at `op` opacity ("#rrggbbaa").
local function fade(color: string, op: number): string
	if type(color) ~= "string" or string.sub(color, 1, 1) ~= "#" then
		return color
	end
	local hex = string.sub(color, 2, 7)
	return "#" .. hex .. string.format("%02x", math.clamp(math.floor(op * 255 + 0.5), 0, 255))
end

-- (dx, dy) snapped to the nearest 45° (Shift).
local function snap45(dx: number, dy: number): (number, number)
	local len = math.sqrt(dx * dx + dy * dy)
	if len < 1e-9 then
		return dx, dy
	end
	local a = math.floor(math.atan2(dy, dx) / (math.pi / 4) + 0.5) * (math.pi / 4)
	return math.cos(a) * len, math.sin(a) * len
end
M.snap45 = snap45

local function empty_sel(): any
	return { pts = {}, segs = {}, handles = {} }
end

--[[ env:
  ui, ix() → index, view() → {x, y, zoom}, root_v(ri) → version,
  send(ops, label, opts?), insert(node, parent, x, y, label, after?),
  drop_target(x, y) → parent id, select(ids), sel() → ids,
  live(per_root?) (canvas set_live; nil clears), tool (state), cursor (state),
  source (node(id, done)), toast(title, body?), log(text)?, rev (state)
]]
function M.new(env: any): any
	local ui = env.ui
	local self: any = {}
	-- The session: the layer whose points are edited (`id`), or a new path
	-- being drawn (`fresh`, in Canvas units).
	local S: any = nil
	local drag: any = nil
	local hover: any = nil
	local pointer: { x: number, y: number }? = nil -- tab point under the pointer
	local last_click: any = nil
	local nudge = { dx = 0, dy = 0, gen = 0 }
	local sync_queued = false
	local polling = false
	M.ctls[self] = true

	-- (the inspector redraws when what it shows changes, not on every move)
	if M.panel == nil and ui.state then
		M.panel = ui.state("design-lab.vector.panel", "")
	end
	local function bump()
		env.rev:set(env.rev:peek() + 1)
		if M.panel then
			local sig = "none"
			if S then
				local keys = {}
				for k in S.sel.pts do
					table.insert(keys, k)
				end
				table.sort(keys)
				sig = `{S.id or "new"}|{table.concat(keys, ",")}|{next(S.sel.segs) ~= nil}|{S.cut == true}|{S.draft ~= nil}|{S.committed or ""}|{S.loading == true}|{S.auto}|{S.rule}`
			end
			if M.panel:peek() ~= sig then
				M.panel:set(sig)
			end
		end
	end

	-- A pointer event with its modifiers (a move may not carry them).
	local function norm(e: any): any
		local m = ui.modifiers
		local function held(name: string): boolean
			local st = m and m[name]
			if st and st.peek then
				local ok, v = pcall(st.peek, st)
				return ok and v == true
			end
			return false
		end
		return {
			local_x = e.local_x,
			local_y = e.local_y,
			clicks = e.clicks,
			shift = e.shift == true or held("shift"),
			alt = e.alt == true or held("alt"),
			ctrl = e.ctrl == true or held("control"),
			meta = e.meta == true or held("meta"),
		}
	end
	self.norm = norm

	local function node_of(id: string?): any?
		if not id then
			return nil
		end
		return env.ix().by[id]
	end

	-- Geometry → Canvas for the session's layer as the index draws it now.
	local function g2c(): any
		if not S then
			return IDENT
		end
		if S.fresh then
			return IDENT
		end
		local n = node_of(S.id)
		if not n then
			return IDENT
		end
		local it = n.it
		local w, h = it.box.w, it.box.h
		local sh = it.shape
		local vb
		if sh and sh.k == "path" then
			local raw = if sh.vb then { sh.vb.x, sh.vb.y, sh.vb.w, sh.vb.h } else nil
			vb = V.view_of(raw, w, h)
		else
			vb = { 0, 0, if w > 0 then w else 1, if h > 0 then h else 1 }
		end
		S.vb, S.w, S.h = vb, w, h
		return compose(n.m, V.to_box(vb, w, h))
	end
	local function c2s(): any
		local v = env.view()
		return { a = v.zoom, b = 0, c = 0, d = v.zoom, e = v.x, f = v.y }
	end
	local function g2s(): any
		return compose(c2s(), g2c())
	end
	-- A Canvas point in geometry units.
	local function to_geo(cx: number, cy: number): (number, number)
		return ap(invert(g2c()), cx, cy)
	end
	-- A Canvas vector in geometry units (no translation).
	local function vec_geo(dx: number, dy: number): (number, number)
		local m = invert(g2c())
		return m.a * dx + m.c * dy, m.b * dx + m.d * dy
	end

	function self.has(id: string): boolean
		return node_of(id) ~= nil
	end
	function self.active(): boolean
		return S ~= nil
	end
	function self.editing_id(): string?
		return if S and not S.fresh then S.id else nil
	end
	function self.drafting(): boolean
		return S ~= nil and S.draft ~= nil
	end
	function self.session(): any
		return S
	end
	function self.dragging(): boolean
		return drag ~= nil
	end

	local function editable(n: any): (boolean, string?)
		return M.editable_item(n and n.id, n and n.it)
	end
	self.editable = editable

	local function summary_mode(): string?
		if not S or not S.path then
			return nil
		end
		local k = first_key(S.sel.pts)
		if not k then
			local hk = first_key(S.sel.handles)
			k = if hk then string.match(hk, "^(%d+:%d+)") else nil
		end
		if not k then
			return nil
		end
		local ci, i = split_key(k)
		local c = S.path.contours[ci]
		local p = c and c.pts[i]
		if not p then
			return nil
		end
		return S.modes[k] or V.point_mode(p)
	end
	self.summary_mode = summary_mode

	-- Live: the layer drawn with the session's path before the edit lands
	-- (in its current viewBox and box, so nothing jumps).
	local function show_live()
		if not S or S.fresh or not S.path then
			return
		end
		local n = node_of(S.id)
		if not n then
			return
		end
		g2c()
		local shape = { k = "path", d = V.serialize(S.path, 4), vb = { x = S.vb[1], y = S.vb[2], w = S.vb[3], h = S.vb[4] }, rule = if S.rule == "evenodd" then "evenodd" else "nonzero" }
		env.live({ [n.root] = { shapes = { [S.id] = shape } } })
	end

	local function reset_sel()
		if S then
			S.sel = empty_sel()
		end
	end

	-- Loads the layer's file values (its geometry, viewBox, the file format keys) and
	-- builds the editable path.
	local function load(id: string, keep_sel: boolean?)
		local n = node_of(id)
		if not n then
			return
		end
		S.loading = true
		local asked = (S.asked or 0) + 1
		S.asked = asked
		env.source.node(id, function(info: any?)
			if not S or S.id ~= id or S.asked ~= asked then
				return
			end
			S.loading = false
			local raw = info and info.node
			local n2 = node_of(id)
			if type(raw) ~= "table" or not n2 then
				env.toast("Couldn't read the layer's points", "Select it and press Enter to try again")
				self.exit()
				return
			end
			local w, h = n2.it.box.w, n2.it.box.h
			local path
			if raw.type == "path" then
				local p, err = V.parse(raw.geometry or "")
				if err then
					env.toast("Some of this path couldn't be read", "Editing keeps the part before " .. err)
				end
				path = p
				S.auto = V.is_auto(raw)
				S.converted = false
			else
				path = V.from_shape(raw, w, h)
				S.auto = true
				S.converted = true
			end
			if not path then
				self.exit()
				return
			end
			local before = S.path
			S.path = path
			S.raw = raw
			S.rule = if raw.fillRule == "evenodd" then "evenodd" else "nonzero"
			S.rot = tonumber(raw.rotation) or 0
			S.fx, S.fy = raw.flipX == true, raw.flipY == true
			S.lin = M.own_lin(n2, node_of(n2.it.p), S.fx, S.fy)
			S.committed = if raw.type == "path" then raw.geometry else nil
			if not keep_sel or not before or V.count_points(before) ~= V.count_points(path) then
				reset_sel()
				S.modes = {}
			end
			bump()
		end)
	end

	function self.enter(id: string): boolean
		local n = node_of(id)
		local ok, why = editable(n)
		if not ok then
			if why then
				env.toast(why)
			end
			return false
		end
		if S and S.id == id then
			return true
		end
		self.exit()
		S = { id = id, sel = empty_sel(), modes = {}, rule = "nonzero", auto = true, rot = 0 }
		M.active = self
		env.select({ id })
		load(id)
		if env.log then
			env.log(`vector: edit points of {id}`)
		end
		bump()
		return true
	end

	-- Ends the session (a contour being drawn is finished first).
	function self.exit(no_select: boolean?)
		if not S then
			return
		end
		if S.draft then
			self.finish_draft()
		end
		if nudge.dx ~= 0 or nudge.dy ~= 0 then
			self.flush_nudge()
		end
		local id = if S and not S.fresh then S.id else nil
		S = nil
		drag = nil
		hover = nil
		if M.active == self then
			M.active = nil
		end
		if env.tool:peek() == "pen" then
			env.tool:set("move")
		end
		if id and node_of(id) and not no_select then
			env.select({ id })
		end
		bump()
	end

	-- Writes the session's path: one `vector` edit. While one is on its way,
	-- the next waits for its scene (a refit reads the box it made).
	local function commit(label: string)
		if not S or S.fresh or not S.path then
			return
		end
		local n = node_of(S.id)
		if not n then
			self.exit()
			return
		end
		if S.inflight and env.root_v(n.root) ~= S.sent_v then
			S.inflight = false
		end
		if S.inflight then
			S.queued = label
			show_live()
			bump()
			self.poll()
			return
		end
		if V.count_points(S.path) == 0 then
			local id = S.id
			S = nil
			if M.active == self then
				M.active = nil
			end
			env.live(nil)
			env.send({ { op = "delete", ids = { id } } }, label)
			env.select({})
			bump()
			return
		end
		g2c()
		local fit = V.refit(S.path, S.vb, S.w, S.h, S.auto, S.lin or S.rot, S.fx, S.fy)
		local op: any = { op = "vector", id = S.id, geometry = fit.geometry, viewBox = fit.viewBox, width = fit.width, height = fit.height, dx = fit.dx, dy = fit.dy, auto = S.auto, fillRule = S.rule }
		show_live()
		S.inflight = true
		S.sent_v = env.root_v(n.root)
		S.committed = fit.geometry
		S.converted = false
		local id = S.id
		self.poll()
		env.send({ op }, label, {
			done = function(ok: boolean, res: any)
				if not S or S.id ~= id then
					return
				end
				if not ok then
					S.inflight = false
					S.queued = nil
					env.live(nil)
					env.toast(`{label} failed`, if type(res) == "string" then res else "The layer is back as it was")
					load(id)
				end
			end,
		})
		bump()
	end
	self.commit = commit

	-- Waits for an edit's scene (up to ~3 s, then reads the layer again).
	function self.poll()
		if not S or polling then
			return
		end
		polling = true
		local tries = 0
		local function step()
			if not S or not S.inflight then
				polling = false
				return
			end
			tries += 1
			if tries > 180 then
				polling = false
				S.inflight = false
				S.queued = nil
				if not S.fresh and S.id then
					load(S.id, true)
				end
				return
			end
			self.sync()
			if S and S.inflight then
				ui.after(16, step)
			else
				polling = false
			end
		end
		ui.after(16, step)
	end

	-- Called as the overlay draws: a commit's scene landing, an undo, an
	-- agent's edit or the layer gone.
	function self.sync()
		if not S or S.fresh or drag then
			return
		end
		local n = node_of(S.id)
		if not n then
			if not S.inflight then
				S = nil
				if M.active == self then
					M.active = nil
				end
				bump()
			end
			return
		end
		if S.inflight then
			if env.root_v(n.root) ~= S.sent_v then
				S.inflight = false
				local q = S.queued
				S.queued = nil
				if q then
					commit(q)
					return
				end
			else
				return
			end
		end
		if S.loading then
			return
		end
		local picked = env.sel()
		if not table.find(picked, S.id) then
			-- (another layer picked in the Layers panel or by an agent)
			self.exit(true)
			return
		end
		local sh = n.it.shape
		local d = if sh and sh.k == "path" then sh.d else nil
		if d ~= S.committed and not S.draft then
			-- (an undo, a redo or an agent: read the layer again)
			load(S.id, true)
		end
	end

	-- Hit testing (tab points) ---------------------------------------------------------------

	-- The handles shown: the selected points', their neighbours' facing
	-- ones, the selected segments' and the point being drawn's.
	local function shown_handles(): { [string]: boolean }
		local out = {}
		if not S or not S.path then
			return out
		end
		local function add(ci: number, i: number, which: string)
			local p = S.path.contours[ci] and S.path.contours[ci].pts[i]
			if not p then
				return
			end
			if which == "in" and p.ix then
				out[`{ci}:{i}:in`] = true
			elseif which == "out" and p.ox then
				out[`{ci}:{i}:out`] = true
			end
		end
		for k in S.sel.pts do
			local ci, i = split_key(k)
			local c = S.path.contours[ci]
			if c then
				add(ci, i, "in")
				add(ci, i, "out")
				local pi = V.prev_index(c, i)
				if pi then
					add(ci, pi, "out")
				end
				if i < #c.pts or c.closed then
					add(ci, V.next_index(c, i), "in")
				end
			end
		end
		for k in S.sel.segs do
			local ci, sk = split_key(k)
			local c = S.path.contours[ci]
			if c and sk <= V.seg_count(c) then
				add(ci, sk, "out")
				add(ci, V.next_index(c, sk), "in")
			end
		end
		for k in S.sel.handles do
			local ci, i, which = string.match(k, "^(%d+):(%d+):(%a+)")
			add(tonumber(ci) :: number, tonumber(i) :: number, which :: string)
		end
		if S.draft then
			local c = S.path.contours[S.draft]
			if c and #c.pts > 0 then
				add(S.draft, #c.pts, "in")
				add(S.draft, #c.pts, "out")
			end
		end
		return out
	end
	self.shown_handles = shown_handles

	-- What's under tab point (lx, ly): a handle, a point or a segment.
	local function hit(lx: number, ly: number): any?
		if not S or not S.path then
			return nil
		end
		local m = g2s()
		local best, bd = nil, HIT_PT * HIT_PT
		for hk in shown_handles() do
			local ci, i, which = string.match(hk, "^(%d+):(%d+):(%a+)")
			local p = S.path.contours[tonumber(ci) :: number].pts[tonumber(i) :: number]
			local hx, hy = if which == "in" then p.ix else p.ox, if which == "in" then p.iy else p.oy
			local sx, sy = ap(m, hx, hy)
			local d2 = (sx - lx) ^ 2 + (sy - ly) ^ 2
			if d2 <= bd then
				best, bd = { kind = "handle", c = tonumber(ci), i = tonumber(i), which = which, key = hk }, d2
			end
		end
		local hb, hbd = nil, HIT_PT * HIT_PT
		for ci, c in S.path.contours do
			for i, p in c.pts do
				local sx, sy = ap(m, p.x, p.y)
				local d2 = (sx - lx) ^ 2 + (sy - ly) ^ 2
				if d2 <= hbd then
					hb, hbd = { kind = "pt", c = ci, i = i, key = key_of(ci, i) }, d2
				end
			end
		end
		-- (a point under a handle wins only when it's nearer)
		if hb and (not best or hbd < bd) then
			return hb
		end
		if best then
			return best
		end
		local sp = V.transform(S.path, m)
		local nr = V.nearest(sp, lx, ly)
		if nr and nr.d <= HIT_SEG then
			return { kind = "seg", c = nr.c, k = nr.k, t = nr.t, key = key_of(nr.c, nr.k) }
		end
		return nil
	end
	self.hit = hit

	-- Pointer ----------------------------------------------------------------------------------

	local function double(target: string, lx: number, ly: number, e: any): boolean
		local now = ui.now()
		local lc = last_click
		local again = (e.clicks or 1) >= 2 or (lc ~= nil and lc.key == target and now - lc.at < DOUBLE_MS and math.abs(lc.x - lx) <= 4 and math.abs(lc.y - ly) <= 4)
		last_click = if again then nil else { at = now, key = target, x = lx, y = ly }
		return again
	end

	local function sel_points_set(): { [string]: boolean }
		local set = table.clone(S.sel.pts)
		for k in S.sel.segs do
			local ci, sk = split_key(k)
			local c = S.path.contours[ci]
			if c and sk <= V.seg_count(c) then
				set[key_of(ci, sk)] = true
				set[key_of(ci, V.next_index(c, sk))] = true
			end
		end
		return set
	end

	local function start_drag(kind: string, e: any, cx: number, cy: number, extra: any?)
		drag = { kind = kind, cx = cx, cy = cy, lx = e.local_x, ly = e.local_y, base = V.clone(S.path), moved = false, shift = e.shift, alt = e.alt }
		for k, v in extra or {} do
			drag[k] = v
		end
	end

	-- Starts a contour at a Canvas point: a new path when no layer is edited.
	local function begin_contour(cx: number, cy: number, e: any)
		if not S then
			S = { fresh = true, path = { contours = {} }, sel = empty_sel(), modes = {}, rule = "nonzero", auto = true, rot = 0 }
			S.parent = env.drop_target(cx, cy)
			M.active = self
		end
		local gx, gy = to_geo(px(cx), px(cy))
		table.insert(S.path.contours, { pts = { { x = gx, y = gy } }, closed = false })
		S.draft = #S.path.contours
		S.sel = empty_sel()
		S.sel.pts[key_of(S.draft, 1)] = true
		start_drag("pen_handle", e, cx, cy, { ci = S.draft, i = 1 })
	end

	-- The pen's press.
	local function pen_press(e: any, cx: number, cy: number): boolean
		if S and not S.fresh and not S.path then
			return true -- (the layer's points are still loading)
		end
		local h = if S then hit(e.local_x, e.local_y) else nil
		if S and S.draft then
			local c = S.path.contours[S.draft]
			local n = #c.pts
			if h and h.kind == "pt" and h.c == S.draft and h.i == 1 and n >= 2 then
				c.closed = true
				start_drag("pen_close", e, cx, cy, { ci = S.draft })
				return true
			end
			if h and h.kind == "pt" and h.c == S.draft and h.i == n and n >= 1 then
				-- (the last point again: a corner from here on)
				c.pts[n].ox, c.pts[n].oy = nil, nil
				bump()
				return true
			end
			local gx, gy = to_geo(px(cx), px(cy))
			if e.shift and n >= 1 then
				local lp = c.pts[n]
				local sx0, sy0 = ap(g2c(), lp.x, lp.y)
				local dx, dy = snap45(cx - sx0, cy - sy0)
				gx, gy = to_geo(px(sx0 + dx), px(sy0 + dy))
			end
			table.insert(c.pts, { x = gx, y = gy })
			S.sel = empty_sel()
			S.sel.pts[key_of(S.draft, #c.pts)] = true
			start_drag("pen_handle", e, cx, cy, { ci = S.draft, i = #c.pts })
			show_live()
			bump()
			return true
		end
		if S and not S.fresh and S.path then
			if h and h.kind == "pt" and e.alt then
				S.sel = empty_sel()
				S.sel.pts[h.key] = true
				start_drag("points", e, cx, cy, { set = { [h.key] = true }, anchor = h })
				bump()
				return true
			end
			if h and h.kind == "pt" and V.is_end(S.path, h.c, h.i) then
				-- (an open end: drawing goes on from it)
				local c = S.path.contours[h.c]
				if h.i == 1 and #c.pts > 1 then
					V.reverse(c)
				end
				S.draft = h.c
				S.sel = empty_sel()
				S.sel.pts[key_of(h.c, #c.pts)] = true
				bump()
				return true
			end
			if h and h.kind == "seg" then
				local at = V.insert(S.path, h.c, h.k, h.t)
				S.sel = empty_sel()
				S.sel.pts[key_of(h.c, at)] = true
				commit("Insert point")
				start_drag("points", e, cx, cy, { set = { [key_of(h.c, at)] = true }, anchor = { c = h.c, i = at } })
				drag.base = V.clone(S.path)
				return true
			end
			if h and h.kind == "pt" then
				S.sel = empty_sel()
				S.sel.pts[h.key] = true
				start_drag("points", e, cx, cy, { set = { [h.key] = true }, anchor = h })
				bump()
				return true
			end
			if h and h.kind == "handle" then
				return false -- (the select press handles it)
			end
		end
		begin_contour(cx, cy, e)
		bump()
		return true
	end

	-- The press on the board, `cx`, `cy` its Canvas point. True when the
	-- vector mode took it (the canvas's own press then does nothing).
	function self.press(e0: any, cx: number, cy: number): boolean
		local e = norm(e0)
		local tool = env.tool:peek()
		if tool == "pen" then
			if pen_press(e, cx, cy) then
				return true
			end
		end
		if not S or S.fresh or not S.path then
			return false
		end
		if tool ~= "move" and tool ~= "pen" then
			self.exit()
			return false
		end
		local h = hit(e.local_x, e.local_y)
		local target = if h then h.key .. h.kind else "empty"
		local dbl = double(target, e.local_x, e.local_y, e)
		local cmd = e.ctrl or e.meta
		if S.cut then
			if h and h.kind == "pt" then
				if V.cut_at(S.path, h.c, h.i) then
					reset_sel()
					commit("Cut path")
				end
			elseif h and h.kind == "seg" then
				V.cut_segment(S.path, h.c, h.k, h.t)
				reset_sel()
				commit("Cut path")
			end
			return true
		end
		if not h then
			if dbl then
				self.exit()
				return true
			end
			if not e.shift then
				reset_sel()
			end
			start_drag("marquee", e, cx, cy, { keep = if e.shift then table.clone(S.sel.pts) else {} })
			bump()
			return true
		end
		if h.kind == "handle" then
			S.sel = empty_sel()
			S.sel.handles[h.key] = true
			local pk = key_of(h.c, h.i)
			local p = S.path.contours[h.c].pts[h.i]
			local mode = S.modes[pk] or V.point_mode(p)
			if e.alt then
				mode = "free"
				S.modes[pk] = "free"
			elseif cmd then
				mode = "mirror"
				S.modes[pk] = "mirror"
			end
			if mode == "straight" then
				mode = "free"
			end
			start_drag("handle", e, cx, cy, { h = h, mode = mode })
			bump()
			return true
		end
		if h.kind == "pt" then
			if dbl and not e.shift then
				local mode = V.toggle_smooth(S.path, h.c, h.i)
				S.modes[h.key] = nil
				S.sel = empty_sel()
				S.sel.pts[h.key] = true
				commit(if mode == "straight" then "Corner point" else "Smooth point")
				return true
			end
			if cmd then
				S.sel = empty_sel()
				S.sel.pts[h.key] = true
				S.modes[h.key] = "mirror"
				start_drag("pull", e, cx, cy, { h = h })
				bump()
				return true
			end
			if e.shift then
				if S.sel.pts[h.key] then
					S.sel.pts[h.key] = nil
				else
					S.sel.pts[h.key] = true
				end
				S.sel.handles = {}
				bump()
				return true
			end
			if not S.sel.pts[h.key] then
				S.sel = empty_sel()
				S.sel.pts[h.key] = true
			end
			S.sel.handles = {}
			local set = sel_points_set()
			if e.alt then
				-- (drag off a copy)
				local made = V.duplicate(S.path, set, 0, 0)
				S.sel = empty_sel()
				set = {}
				for _, k in made do
					S.sel.pts[k] = true
					set[k] = true
				end
				start_drag("points", e, cx, cy, { set = set, label = "Duplicate points", force = true })
			else
				start_drag("points", e, cx, cy, { set = set, anchor = h, solo = count(S.sel.pts) > 1 })
			end
			bump()
			return true
		end
		-- a segment
		if dbl and cmd then
			V.straighten(S.path, h.c, h.k)
			commit("Straighten segment")
			return true
		end
		if dbl then
			S.sel = empty_sel()
			for i in S.path.contours[h.c].pts do
				S.sel.pts[key_of(h.c, i)] = true
			end
			bump()
			return true
		end
		if cmd then
			S.sel = empty_sel()
			S.sel.segs[h.key] = true
			start_drag("bend", e, cx, cy, { h = h, isolate = e.alt })
			bump()
			return true
		end
		if e.alt then
			local at = V.insert(S.path, h.c, h.k, h.t)
			S.sel = empty_sel()
			S.sel.pts[key_of(h.c, at)] = true
			commit("Insert point")
			start_drag("points", e, cx, cy, { set = { [key_of(h.c, at)] = true }, anchor = { c = h.c, i = at } })
			return true
		end
		if e.shift then
			if S.sel.segs[h.key] then
				S.sel.segs[h.key] = nil
			else
				S.sel.segs[h.key] = true
			end
		elseif not S.sel.segs[h.key] then
			S.sel = empty_sel()
			S.sel.segs[h.key] = true
		end
		start_drag("points", e, cx, cy, { set = sel_points_set() })
		bump()
		return true
	end

	-- Snaps a moving point (Canvas units) to the other points' x or y within
	-- a few px: the snapped point and the guides.
	local function snap_point(base: any, set: { [string]: boolean }, anchor: any, cx: number, cy: number): (number, number, { any })
		if not snapping() then
			return px(cx), px(cy), {}
		end
		local v = env.view()
		local tol = 5 / v.zoom
		local m = g2c()
		local bx, by, bdx, bdy = nil, nil, tol, tol
		for ci, c in base.contours do
			for i, p in c.pts do
				if not set[key_of(ci, i)] and not (anchor and anchor.c == ci and anchor.i == i) then
					local px, py = ap(m, p.x, p.y)
					if math.abs(px - cx) < bdx then
						bx, bdx = px, math.abs(px - cx)
					end
					if math.abs(py - cy) < bdy then
						by, bdy = py, math.abs(py - cy)
					end
				end
			end
		end
		local guides = {}
		if bx then
			cx = bx
			table.insert(guides, { "x", bx })
		else
			cx = px(cx)
		end
		if by then
			cy = by
			table.insert(guides, { "y", by })
		else
			cy = px(cy)
		end
		return cx, cy, guides
	end

	function self.move(e0: any, cx: number, cy: number)
		local e = norm(e0)
		pointer = { x = e.local_x, y = e.local_y }
		local d = drag
		if not d then
			return
		end
		if not d.moved and math.abs(e.local_x - d.lx) < 3 and math.abs(e.local_y - d.ly) < 3 and d.kind ~= "pen_handle" and d.kind ~= "pen_close" then
			return
		end
		if (d.kind == "pen_handle" or d.kind == "pen_close") and not d.moved and math.abs(e.local_x - d.lx) < 2 and math.abs(e.local_y - d.ly) < 2 then
			return
		end
		d.moved = true
		local k = d.kind
		if k == "marquee" then
			d.rect = { math.min(d.lx, e.local_x), math.min(d.ly, e.local_y), math.abs(e.local_x - d.lx), math.abs(e.local_y - d.ly) }
			local m = g2s()
			local pts = table.clone(d.keep)
			local r = d.rect
			for ci, c in S.path.contours do
				for i, p in c.pts do
					local sx, sy = ap(m, p.x, p.y)
					if sx >= r[1] and sx <= r[1] + r[3] and sy >= r[2] and sy <= r[2] + r[4] then
						pts[key_of(ci, i)] = true
					end
				end
			end
			S.sel = empty_sel()
			S.sel.pts = pts
			bump()
			return
		end
		if k == "points" then
			local tx, ty = cx, cy
			local ddx, ddy = tx - d.cx, ty - d.cy
			if e.shift then
				if math.abs(ddx) > math.abs(ddy) then
					ddy = 0
				else
					ddx = 0
				end
			end
			d.guides = nil
			if d.anchor and not e.shift then
				local p = d.base.contours[d.anchor.c] and d.base.contours[d.anchor.c].pts[d.anchor.i]
				if p then
					local ax, ay = ap(g2c(), p.x, p.y)
					local nx, ny, guides = snap_point(d.base, d.set, d.anchor, ax + ddx, ay + ddy)
					ddx, ddy = nx - ax, ny - ay
					d.guides = guides
				end
			elseif d.anchor then
				-- (Shift: only the moving axis lands on the pixel grid)
				local p = d.base.contours[d.anchor.c] and d.base.contours[d.anchor.c].pts[d.anchor.i]
				if p then
					local ax, ay = ap(g2c(), p.x, p.y)
					if ddx ~= 0 then
						ddx = px(ax + ddx) - ax
					end
					if ddy ~= 0 then
						ddy = px(ay + ddy) - ay
					end
				end
			end
			local gx, gy = vec_geo(ddx, ddy)
			S.path = V.clone(d.base)
			V.move_points(S.path, d.set, gx, gy)
		elseif k == "handle" or k == "pull" then
			local h = d.h
			local p = d.base.contours[h.c].pts[h.i]
			local ax, ay = ap(g2c(), p.x, p.y)
			local tx, ty = cx, cy
			if e.shift then
				local dx, dy = snap45(tx - ax, ty - ay)
				tx, ty = ax + dx, ay + dy
			end
			local gx, gy = to_geo(tx, ty)
			S.path = V.clone(d.base)
			if k == "pull" then
				V.pull(S.path, h.c, h.i, gx, gy)
			else
				local mode = if e.alt then "free" else d.mode
				V.set_handle(S.path, h.c, h.i, h.which, gx, gy, mode)
			end
		elseif k == "bend" then
			local h = d.h
			local gx, gy = to_geo(cx, cy)
			S.path = V.bend(d.base, h.c, h.k, h.t, gx, gy, d.isolate or e.alt)
		elseif k == "pen_handle" or k == "pen_close" then
			local ci = d.ci
			local c = S.path.contours[ci]
			local i = if k == "pen_close" then 1 else d.i
			local p = c.pts[i]
			local ax, ay = ap(g2c(), p.x, p.y)
			local tx, ty = cx, cy
			if e.shift then
				local dx, dy = snap45(tx - ax, ty - ay)
				tx, ty = ax + dx, ay + dy
			end
			local gx, gy = to_geo(tx, ty)
			if k == "pen_close" then
				-- (closing on the first point: its handles, the incoming one toward the drag)
				V.set_handle(S.path, ci, 1, "in", 2 * p.x - gx, 2 * p.y - gy, if e.alt then "free" else "mirror")
			elseif e.alt and p.ix then
				V.set_handle(S.path, ci, i, "out", gx, gy, "free")
			else
				V.pull(S.path, ci, i, gx, gy)
			end
		end
		show_live()
		bump()
	end

	-- The pointer over the board with nothing pressed: hover and cursor.
	-- True when the vector mode owns the cursor.
	function self.hover_at(e0: any): boolean
		local e = norm(e0)
		pointer = { x = e.local_x, y = e.local_y }
		local tool = env.tool:peek()
		if not S then
			if tool == "pen" then
				env.cursor:set("crosshair")
				return true
			end
			return false
		end
		local h = hit(e.local_x, e.local_y)
		local was = hover
		hover = h
		if S.cut then
			env.cursor:set("crosshair")
		elseif tool == "pen" then
			env.cursor:set(if h and h.kind ~= "seg" then "pointer" else "crosshair")
		else
			env.cursor:set(if h then "pointer" else "default")
		end
		if (was and was.key .. was.kind) ~= (h and h.key .. h.kind) or S.draft then
			bump()
		end
		return true
	end

	function self.release(_e: any)
		local d = drag
		drag = nil
		if not d or not S then
			return
		end
		local k = d.kind
		if k == "marquee" then
			bump()
			return
		end
		if k == "pen_handle" then
			bump()
			return
		end
		if k == "pen_close" then
			self.finish_draft()
			return
		end
		if not d.moved then
			if k == "points" and d.solo and d.anchor then
				-- (a click on one of several selected points selects it alone)
				S.sel = empty_sel()
				S.sel.pts[d.anchor.key or key_of(d.anchor.c, d.anchor.i)] = true
			end
			if d.force then
				commit(d.label)
				return
			end
			show_live()
			bump()
			return
		end
		local labels = { points = d.label or "Move points", handle = "Move handle", pull = "Pull handles", bend = "Bend segment" }
		if k == "handle" and S.modes[key_of(d.h.c, d.h.i)] == nil then
			S.modes[key_of(d.h.c, d.h.i)] = d.mode
		end
		commit(labels[k] or "Edit points")
	end

	-- Ends the contour being drawn: a fresh path goes in as a new layer.
	function self.finish_draft()
		if not S or not S.draft then
			return
		end
		local ci = S.draft
		S.draft = nil
		local c = S.path.contours[ci]
		if c and #c.pts < 2 then
			table.remove(S.path.contours, ci)
		elseif c and not c.closed then
			local last = c.pts[#c.pts]
			last.ox, last.oy = nil, nil
		end
		if S.fresh then
			local path = S.path
			local parent = S.parent or ""
			S = nil
			if M.active == self then
				M.active = nil
			end
			env.tool:set("move")
			bump()
			if V.count_points(path) < 2 then
				return
			end
			local tb = V.tight_box(path) :: { number }
			local local_path = V.transform(path, { a = 1, b = 0, c = 0, d = 1, e = -tb[1], f = -tb[2] })
			local closed = false
			for _, cc in path.contours do
				closed = closed or cc.closed
			end
			local node: any = {
				type = "path",
				name = "Vector",
				width = tb[3],
				height = tb[4],
				geometry = V.serialize(local_path),
				viewBox = { 0, 0, tb[3], tb[4] },
				stroke = { fill = "#000000", thickness = 1.5, align = "center" },
			}
			if closed then
				node.fill = "#D9D9D9"
			end
			env.insert(node, parent, tb[1], tb[2], "Draw path", function(ids: { string })
				if ids and ids[1] then
					env.select({ ids[1] })
				end
			end)
			return
		end
		env.tool:set("move")
		commit("Draw path")
	end

	-- Keys -------------------------------------------------------------------------------------

	function self.flush_nudge()
		if nudge.dx == 0 and nudge.dy == 0 then
			return
		end
		nudge.dx, nudge.dy = 0, 0
		commit("Nudge points")
	end

	local function select_all()
		S.sel = empty_sel()
		for ci, c in S.path.contours do
			for i in c.pts do
				S.sel.pts[key_of(ci, i)] = true
			end
		end
		bump()
	end

	local function join()
		local ends = {}
		for k in sel_points_set() do
			local ci, i = split_key(k)
			if V.is_end(S.path, ci, i) then
				table.insert(ends, { c = ci, i = i })
			end
		end
		if #ends ~= 2 then
			-- (a whole open contour selected: close it)
			local only: number? = nil
			for k in S.sel.pts do
				local ci = split_key(k)
				only = if only == nil or only == ci then ci else -1
			end
			local c = only and only > 0 and S.path.contours[only]
			if c and not c.closed and #c.pts >= 2 then
				ends = { { c = only, i = 1 }, { c = only, i = #c.pts } }
			else
				env.toast("Select two end points to join")
				return
			end
		end
		table.sort(ends, function(a, b)
			return a.c < b.c or (a.c == b.c and a.i < b.i)
		end)
		local joined, why = V.connect(S.path, ends[1], ends[2])
		if not joined then
			env.toast(why or "These points can't be joined")
			return
		end
		S.sel = empty_sel()
		S.sel.pts[joined] = true
		S.modes = {}
		commit("Join points")
	end
	self.join = join

	local function delete_sel()
		local what = V.delete(S.path, { pts = S.sel.pts, segs = S.sel.segs, handles = S.sel.handles })
		if not what then
			return false
		end
		reset_sel()
		S.modes = {}
		commit(if what == "handles" then "Delete handles" elseif what == "segments" then "Delete segments" else "Delete points")
		return true
	end

	local TOOL_KEYS = { r = true, o = true, l = true, t = true, f = true }

	-- A key on the board; true when the vector mode used it. `sel` is the
	-- canvas's selection (Enter edits a single path or shape).
	function self.key(k: any, sel: { string }?): boolean
		if k.editing then
			return false
		end
		local key = k.key
		local lower = if type(key) == "string" then string.lower(key) else key
		if not S then
			if key == "Enter" and not k.cmd and not k.shift and not k.alt and sel and #sel == 1 then
				local n = node_of(sel[1])
				if n and editable(n) then
					return self.enter(sel[1])
				end
			end
			return false
		end
		-- drawing
		if S.draft then
			local c = S.path.contours[S.draft]
			if key == "Escape" or key == "Enter" then
				self.finish_draft()
				if S and key == "Escape" then
					-- (Esc ends the contour; a second Esc ends editing)
				end
				return true
			end
			if key == "Backspace" or key == "Delete" or (k.cmd and lower == "z" and not k.shift) then
				if c and #c.pts > 1 then
					table.remove(c.pts)
					local n = #c.pts
					S.sel = empty_sel()
					S.sel.pts[key_of(S.draft, n)] = true
				else
					if c then
						table.remove(S.path.contours, S.draft)
					end
					S.draft = nil
					if S.fresh then
						S = nil
						if M.active == self then
							M.active = nil
						end
					end
				end
				show_live()
				bump()
				return true
			end
		end
		if S.fresh then
			return false
		end
		if not S.path then
			return key == "Escape" or key == "Enter"
		end
		if key == "Escape" then
			if S.cut then
				S.cut = false
				bump()
				return true
			end
			self.exit()
			return true
		end
		if key == "Enter" and not k.cmd then
			self.exit()
			return true
		end
		if (key == "Backspace" or key == "Delete") and not k.cmd then
			delete_sel()
			return true
		end
		if k.cmd and not k.shift and lower == "a" then
			select_all()
			return true
		end
		if k.cmd and not k.shift and lower == "d" then
			local made = V.duplicate(S.path, sel_points_set(), 0, 0)
			if #made > 0 then
				S.sel = empty_sel()
				for _, mk in made do
					S.sel.pts[mk] = true
				end
				commit("Duplicate points")
			end
			return true
		end
		if k.cmd and not k.shift and lower == "j" then
			join()
			return true
		end
		local arrows = { ArrowLeft = { -1, 0 }, ArrowRight = { 1, 0 }, ArrowUp = { 0, -1 }, ArrowDown = { 0, 1 } }
		local a = arrows[key]
		if a and not k.cmd then
			local set = sel_points_set()
			if next(set) == nil then
				return true
			end
			local step = if k.shift then 10 else 1
			local gx, gy = vec_geo(a[1] * step, a[2] * step)
			V.move_points(S.path, set, gx, gy)
			nudge.dx += a[1] * step
			nudge.dy += a[2] * step
			nudge.gen += 1
			local mine = nudge.gen
			show_live()
			bump()
			ui.after(NUDGE_MS, function()
				if nudge.gen == mine then
					self.flush_nudge()
				end
			end)
			return true
		end
		if not k.cmd and not k.alt then
			if lower == "p" then
				S.cut = false
				env.tool:set("pen")
				bump()
				return true
			elseif lower == "v" and not k.shift then
				S.cut = false
				env.tool:set("move")
				bump()
				return true
			elseif lower == "x" and not k.shift then
				S.cut = not S.cut
				env.tool:set("move")
				bump()
				return true
			elseif TOOL_KEYS[lower] then
				self.exit()
				return false
			end
		end
		return false
	end

	-- Inspector actions ------------------------------------------------------------------------

	-- The selected point's position in the layer's box (points), or nil.
	function self.point_xy(): (number?, number?)
		if not S or not S.path then
			return nil, nil
		end
		local k = first_key(S.sel.pts)
		if not k then
			return nil, nil
		end
		local ci, i = split_key(k)
		local p = S.path.contours[ci] and S.path.contours[ci].pts[i]
		if not p then
			return nil, nil
		end
		g2c()
		local m = V.to_box(S.vb, S.w, S.h)
		return ap(m, p.x, p.y)
	end
	function self.set_point_xy(x: number?, y: number?)
		if not S or not S.path then
			return
		end
		local cx, cy = self.point_xy()
		if cx == nil then
			return
		end
		local m = V.to_box(S.vb, S.w, S.h)
		local dx, dy = (x or cx) - cx, (y or cy) - (cy :: number)
		local gx, gy = (if m.a ~= 0 then dx / m.a else 0), (if m.d ~= 0 then dy / m.d else 0)
		V.move_points(S.path, sel_points_set(), gx, gy)
		commit("Move points")
	end
	function self.set_mode(mode: string)
		if not S or not S.path then
			return
		end
		local any = false
		local targets = sel_points_set()
		for hk in S.sel.handles do
			local ci, i = string.match(hk, "^(%d+):(%d+):")
			targets[`{ci}:{i}`] = true
		end
		for k in targets do
			local ci, i = split_key(k)
			V.set_mode(S.path, ci, i, mode)
			S.modes[k] = if mode == "free" then "free" else nil
			any = true
		end
		if any then
			commit(if mode == "straight" then "Corner point" else "Point type")
		end
	end
	function self.straighten_selected()
		if not S or not S.path then
			return
		end
		local any = false
		for k in S.sel.segs do
			local ci, sk = split_key(k)
			V.straighten(S.path, ci, sk)
			any = true
		end
		if not any then
			-- (selected points: the segments between them)
			for k in S.sel.pts do
				local ci, i = split_key(k)
				local c = S.path.contours[ci]
				local ni = if c and (i < #c.pts or c.closed) then V.next_index(c, i) else nil
				if ni and S.sel.pts[key_of(ci, ni)] then
					V.straighten(S.path, ci, i)
					any = true
				end
			end
		end
		if any then
			commit("Straighten segment")
		else
			env.toast("Select a segment to straighten")
		end
	end
	-- Reverse path direction: the contours with something selected, or all;
	-- the selection follows its points.
	function self.reverse()
		if not S or not S.path or S.draft then
			return false
		end
		local only: { [number]: boolean } = {}
		local any = false
		for _, set in { S.sel.pts, S.sel.segs, S.sel.handles } do
			for k in set do
				local ci = tonumber(string.match(k, "^(%d+):"))
				if ci then
					only[ci] = true
					any = true
				end
			end
		end
		local which = if any then only else nil
		local sizes = {}
		for ci, c in S.path.contours do
			sizes[ci] = { n = #c.pts, closed = c.closed == true }
		end
		if V.reverse_path(S.path, which) == 0 then
			env.toast("Nothing to reverse")
			return false
		end
		local function moved(ci: number, i: number): number
			local z = sizes[ci]
			if (which == nil or which[ci]) and z and z.n > 1 then
				return V.reversed_index(z.n, z.closed, i)
			end
			return i
		end
		local sel = empty_sel()
		for k in S.sel.pts do
			local ci, i = split_key(k)
			sel.pts[key_of(ci, moved(ci, i))] = true
		end
		for k in S.sel.segs do
			-- (segment k runs k → next; reversed it runs from next's new place)
			local ci, sk = split_key(k)
			local z = sizes[ci]
			if (which == nil or which[ci]) and z and z.n > 1 then
				local nxt = if sk >= z.n then 1 else sk + 1
				sel.segs[key_of(ci, V.reversed_index(z.n, z.closed, nxt))] = true
			else
				sel.segs[k] = true
			end
		end
		for k in S.sel.handles do
			local ci, i, side = string.match(k, "^(%d+):(%d+):(%a+)")
			local c, p = tonumber(ci) :: number, tonumber(i) :: number
			local flip = (which == nil or which[c]) and sizes[c] and sizes[c].n > 1
			local nside = if flip then (if side == "in" then "out" else "in") else side
			sel.handles[`{c}:{moved(c, p)}:{nside}`] = true
		end
		local modes = {}
		for k, v in S.modes do
			local ci, i = split_key(k)
			if ci then
				modes[key_of(ci, moved(ci, i))] = v
			end
		end
		S.sel = sel
		S.modes = modes
		commit("Reverse path direction")
		return true
	end
	function self.delete_selected()
		if S and S.path and not delete_sel() then
			env.toast("Select points, segments or handles to delete")
		end
	end
	-- Winding and viewBox from the inspector while the points are edited.
	function self.set_rule(rule: string)
		if S and S.path and not S.fresh then
			S.rule = if rule == "evenodd" then "evenodd" else "nonzero"
			commit("Winding")
		end
	end
	function self.set_auto(on: boolean)
		if S and S.path and not S.fresh then
			S.auto = on
			commit(if on then "Auto viewBox" else "Fixed viewBox")
		end
	end
	function self.set_cut(on: boolean)
		if S then
			S.cut = on
			env.tool:set("move")
			bump()
		end
	end
	function self.selection_counts(): (number, number, number)
		if not S then
			return 0, 0, 0
		end
		return count(S.sel.pts), count(S.sel.segs), count(S.sel.handles)
	end
	function self.select_all()
		if S and S.path then
			select_all()
		end
	end

	-- Overlay ------------------------------------------------------------------------------------

	function self.draw(c: any, L: any)
		local _ = env.rev:get()
		if not S or not S.path then
			return
		end
		if not sync_queued then
			sync_queued = true
			ui.after(0, function()
				sync_queued = false
				self.sync()
			end)
		end
		local m = g2s()
		local accent = L.accent
		local white = L.handle or "#ffffff"
		-- the outline
		local function seg_path(p: any, ci: number, k: number): any
			local cc = S.path.contours[ci]
			local q = V.bezier(cc, k)
			local x0, y0 = ap(m, q[1], q[2])
			local x1, y1 = ap(m, q[3], q[4])
			local x2, y2 = ap(m, q[5], q[6])
			local x3, y3 = ap(m, q[7], q[8])
			return p:move(x0, y0):cubic(x1, y1, x2, y2, x3, y3)
		end
		local outline = ui.path()
		local any_seg = false
		for ci, cc in S.path.contours do
			for k = 1, V.seg_count(cc) do
				outline = seg_path(outline, ci, k)
				any_seg = true
			end
		end
		if any_seg then
			c:stroke(outline, accent, 1)
		end
		for k in S.sel.segs do
			local ci, sk = split_key(k)
			local cc = S.path.contours[ci]
			if cc and sk <= V.seg_count(cc) then
				c:stroke(seg_path(ui.path(), ci, sk), accent, 2.5)
			end
		end
		if hover and hover.kind == "seg" and not drag then
			local cc = S.path.contours[hover.c]
			if cc and hover.k <= V.seg_count(cc) then
				c:stroke(seg_path(ui.path(), hover.c, hover.k), accent, 2)
			end
		end
		-- the pen's next segment, to the pointer
		local tool = env.tool:peek()
		if S.draft and pointer and tool == "pen" and not drag then
			local cc = S.path.contours[S.draft]
			local lp = cc and cc.pts[#cc.pts]
			if lp then
				local x0, y0 = ap(m, lp.x, lp.y)
				local x1, y1 = ap(m, lp.ox or lp.x, lp.oy or lp.y)
				local px, py = pointer.x, pointer.y
				c:stroke(ui.path():move(x0, y0):cubic(x1, y1, px, py, px, py), fade(accent, 0.6), 1)
			end
		end
		-- snap guides
		if drag and drag.guides then
			local v = env.view()
			for _, g in drag.guides do
				if g[1] == "x" then
					local x = v.x + g[2] * v.zoom
					c:line(x, 0, x, 100000, L.guide or accent, 1)
				else
					local y = v.y + g[2] * v.zoom
					c:line(0, y, 100000, y, L.guide or accent, 1)
				end
			end
		end
		-- handles
		for hk in shown_handles() do
			local ci, i, which = string.match(hk, "^(%d+):(%d+):(%a+)")
			local p = S.path.contours[tonumber(ci) :: number].pts[tonumber(i) :: number]
			local hx, hy = if which == "in" then p.ix else p.ox, if which == "in" then p.iy else p.oy
			local ax, ay = ap(m, p.x, p.y)
			local sx, sy = ap(m, hx, hy)
			c:line(ax, ay, sx, sy, accent, 1)
			local on = S.sel.handles[hk] or (hover and hover.key == hk)
			c:fill(ui.path():ellipse(sx - 3.5, sy - 3.5, 7, 7), if on then accent else white)
			c:stroke(ui.path():ellipse(sx - 3.5, sy - 3.5, 7, 7), accent, 1)
		end
		-- points
		local closable = S.draft and tool == "pen" and hover and hover.kind == "pt" and hover.c == S.draft and hover.i == 1
		for ci, cc in S.path.contours do
			for i, p in cc.pts do
				local sx, sy = ap(m, p.x, p.y)
				local k = key_of(ci, i)
				local on = S.sel.pts[k]
				local r = if hover and hover.kind == "pt" and hover.key == k then 5 else 4
				if closable and ci == S.draft and i == 1 then
					c:stroke(ui.path():ellipse(sx - 8, sy - 8, 16, 16), accent, 1.5)
				end
				c:fill(ui.path():ellipse(sx - r, sy - r, 2 * r, 2 * r), if on then accent else white)
				c:stroke(ui.path():ellipse(sx - r, sy - r, 2 * r, 2 * r), if on then white else accent, 1.5)
			end
		end
		-- the marquee
		if drag and drag.kind == "marquee" and drag.rect then
			local r = drag.rect
			c:rect(r[1], r[2], r[3], r[4], L.marquee or fade(accent, 0.1))
			c:stroke(ui.path():rect(math.floor(r[1]) + 0.5, math.floor(r[2]) + 0.5, math.floor(r[3]), math.floor(r[4])), accent, 1)
		end
	end

	-- The pen's points while a fresh path is drawn and the session's layer
	-- isn't there yet: drawn by `draw` too (identity map).
	function self.forget()
		M.ctls[self] = nil
		if M.active == self then
			M.active = nil
		end
	end

	return self
end

-- Whether a board item's points can be edited, and why not. An Instance's
-- root shows its Component's resolved type (a rectangle, a path) on the
-- board, but its geometry belongs to the Component (maybe a linked
-- library's): it carries `inst`, an unresolved (missing) one stays
-- type "instance", and a layer inside one has a "/" in its id. Only a
-- Component's own layers (the main geometry) are edited.
local EDIT_TYPES = { path = true, rectangle = true, ellipse = true, polygon = true }
function M.editable_item(id: string?, it: any?): (boolean, string?)
	if type(id) ~= "string" or type(it) ~= "table" then
		return false, nil
	end
	if string.find(id, "/", 1, true) or (it.inst ~= nil and it.inst ~= false) then
		return false, "Detach the instance to edit its points"
	end
	if it.t == "instance" then
		return false, "This instance's component is missing"
	end
	if EDIT_TYPES[it.t] then
		return true, nil
	end
	return false, nil
end

-- The controller showing layer `id` (for the inspector's Edit points), or
-- the active one.
function M.for_id(id: string?): any?
	if M.active and (id == nil or M.active.editing_id() == id) then
		return M.active
	end
	if id then
		for ctl in M.ctls do
			if ctl.has(id) then
				return ctl
			end
		end
	end
	return nil
end

return M
