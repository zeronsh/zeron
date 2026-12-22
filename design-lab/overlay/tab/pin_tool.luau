--!nonstrict
-- Design Lab: the board's comment tool.
--
-- Arming: the rail's message button or C (Escape, C again or the button
-- give back the tool used before). While armed:
--   hover        outlines exactly the layer a click would target, with a
--                compact type and name badge (pin_target.luau decides)
--   click        targets a meaningful layer: the button, not its label
--                glyph; Alt targets the deepest layer under the pointer
--   drag (≥5px)  draws a zone; on release it stays outlined with handles
--                and a layer count, and the comment anchors to it
-- Either opens a small entry at the pin. What was targeted (names, ids,
-- types, text, path, frame-local rectangles, the selection) is snapshotted
-- at that moment, not when the note is later queued or sent.
--
-- Enter saves through `source.comment` with `target` (readable context,
-- pin_target.text) and, for a zone, `zone = { x, y, w, h }` (design units
-- from the Screen's top left). After a successful save the note goes to
-- `board.saved(source, sessionId?, note)`; threads queued from the Comments
-- panel still go to `board.add(did, note)`.
--
-- The rail button's secondary click opens its context menu (c.menu_items,
-- under the button) with the checkable "Auto-send comments" (`board.auto` /
-- `board.toggle`, owned by board.luau).
--
-- Wired by design-lab/comments_patch.py (shell, canvas, comments_ui).

local Target = require("./pin_target")

local M = {}

M.TOOL = "comment"
M.ENTRY_W = 248
M.PIN = 24
-- How far (points, either axis) a press moves before it draws a zone.
M.DRAG_THRESHOLD = 5
-- The longest name a badge shows (characters).
M.BADGE_CHARS = 36
-- Targets at most this tall on screen get the entry below them, clear of
-- their badge; taller ones get it beside the pin.
M.ENTRY_BELOW_MAX_H = 240

local function trim(s: string): string
	return (string.gsub(string.gsub(s, "^%s+", ""), "%s+$", ""))
end

-- Canvas rectangle from two corners.
local function rect_of(x0: number, y0: number, x1: number, y1: number): any
	return { x = math.min(x0, x1), y = math.min(y0, y1), w = math.abs(x1 - x0), h = math.abs(y1 - y0) }
end

-- Where a click puts its comment, as the shell's pins read it back:
-- `{ screen, x, y, node?, nx?, ny? }` (x, y on the Screen; nx, ny on the
-- layer) and the pick, or nil off every Screen. `o` = pin_target.pick's.
function M.locate(ix: any, cx: number, cy: number, o: any?): (any?, any?)
	local p = Target.pick(ix, cx, cy, o)
	if not p then
		return nil, nil
	end
	local sb = p.screen.bounds
	local loc: any = { screen = p.screen.id, x = cx - sb[1], y = cy - sb[2] }
	if p.index > 1 then
		local b = p.node.bounds
		loc.node = p.node.id
		loc.nx = cx - b[1]
		loc.ny = cy - b[2]
	end
	return loc, p
end

-- The note a thread becomes for the board: the shell's comment rows, or a
-- new pin. Keeps its snapshot (`target`, `zone`) and pin number (`number`,
-- from the thread's `n` when it has no `number`).
function M.item(t: any): any
	local number = t.number
	if number == nil then
		number = t.n
	end
	return {
		id = t.id,
		node = t.node,
		screen = t.screen,
		text = t.text,
		x = t.x,
		y = t.y,
		target = if type(t.target) == "string" then t.target else nil,
		zone = if type(t.zone) == "table" then t.zone else nil,
		number = number,
	}
end

local function load_board(): any?
	local ok, mod = pcall(function()
		return require("./board")
	end)
	return if ok then mod else nil
end

-- A session value (table with an id, or an id) → its id.
local function session_id(v: any): string?
	if type(v) == "table" then
		v = v.id
	end
	return if type(v) == "string" and v ~= "" then v else nil
end
M.session_id = session_id

-- The tool's controller. `o` = {
--   tool: state (the Canvas's), state(initial) → state (ui.use_state),
--   index() → the Canvas index or nil, view() → { x, y, zoom }? (reactive),
--   inside(n, x, y)? (model.luau's hit test, for turned layers),
--   selection() → { ids }? (the board's, read at the click),
--   comment(args, done(ok, r))?, did() → string?, source? (for board.saved),
--   session: sessionId | () → sessionId? (captured where the shell is built),
--   focus()?, toast(text)?, board() → module? (default require("./board")),
-- }
function M.new(o: any): any
	local c: any = {}
	local tool = o.tool
	-- The draft pin: { n, kind = "point"|"zone", lx, ly, cx, cy, loc, snap,
	-- target, rect (Canvas: the target's box or the zone), badge, count }.
	c.pending = o.state(nil)
	-- What a click would target now: { id, rect, kind, name } (Canvas rect).
	c.hover = o.state(nil)
	-- The zone being drawn: { x, y, w, h, count } (Canvas units).
	c.marquee = o.state(nil)
	c.prev = nil :: string?
	c.draft = ""
	c.busy = false
	c.gesture = nil :: any -- { lx, ly, cx, cy, alt, dragging }
	c.entry_box = { x = 0, y = 0, w = 0, h = 0 } -- the entry, overlay points
	local placed = 0

	local function focus()
		if o.focus then
			o.focus()
		end
	end
	local function toast(text: string)
		if o.toast then
			o.toast(text)
		end
	end
	local function ix(): any
		return if o.index then o.index() else nil
	end
	local function selected(): { string }
		local s = if o.selection then o.selection() else nil
		return if type(s) == "table" then table.clone(s) else {}
	end
	function c.session(): string?
		local s = o.session
		if type(s) == "function" then
			local ok, v = pcall(s)
			s = if ok then v else nil
		end
		return session_id(s)
	end

	-- armed (the rail button lit)
	function c.active(): boolean
		return tool:get() == M.TOOL
	end
	-- the board's pins shown
	function c.showing(): boolean
		return tool:get() == M.TOOL or c.pending:get() ~= nil
	end
	function c.arm()
		local t = tool:peek()
		if t ~= M.TOOL then
			c.prev = t
			tool:set(M.TOOL)
		end
	end
	-- Drop the gesture and every outline (the draft stays).
	function c.clear_marks()
		c.gesture = nil
		if c.marquee:peek() ~= nil then
			c.marquee:set(nil)
		end
		if c.hover:peek() ~= nil then
			c.hover:set(nil)
		end
	end
	function c.restore()
		c.clear_marks()
		c.pending:set(nil)
		c.draft = ""
		if tool:peek() == M.TOOL then
			local p = c.prev
			tool:set(if p and p ~= M.TOOL and p ~= "eyedrop" then p else "move")
		end
		c.prev = nil
	end
	function c.cancel()
		c.restore()
		focus()
	end
	function c.toggle()
		if tool:peek() == M.TOOL or c.pending:peek() ~= nil then
			c.cancel()
		else
			c.arm()
		end
	end

	-- ── targets ─────────────────────────────────────────────────────────

	local function pick_opts(alt: boolean?): any
		return { deep = alt == true, selected = selected(), inside = o.inside }
	end

	-- The pointer moved (no button held) with the tool armed: outline what
	-- a click there would target. `cx == nil`: it left the board.
	function c.hover_at(_lx: number?, _ly: number?, cx: number?, cy: number?, alt: boolean?)
		if cx == nil or cy == nil or c.gesture then
			if cx == nil and c.hover:peek() ~= nil then
				c.hover:set(nil)
			end
			return
		end
		local i = ix()
		local p = Target.pick(i, cx, cy, pick_opts(alt))
		local now = c.hover:peek()
		if not p or p.index <= 1 then
			-- (a Screen's background: the Screen, so the badge says where)
			if p then
				local id = p.screen.id
				if not (now and now.id == id) then
					local b = Target.badge(i, p.screen)
					local sb = p.screen.bounds
					c.hover:set({
						id = id,
						rect = { x = sb[1], y = sb[2], w = sb[3], h = sb[4] },
						kind = "Screen",
						name = b.name,
					})
				end
			elseif now ~= nil then
				c.hover:set(nil)
			end
			return
		end
		local n = p.node
		if now and now.id == n.id then
			return
		end
		local b = Target.badge(i, n)
		local nb = n.bounds
		c.hover:set({ id = n.id, rect = { x = nb[1], y = nb[2], w = nb[3], h = nb[4] }, kind = b.kind, name = b.name })
	end

	-- A click at Canvas (cx, cy): the draft pin on what it targets.
	function c.place_point(lx: number, ly: number, cx: number, cy: number, alt: boolean?): boolean
		local i = ix()
		local loc, p = M.locate(i, cx, cy, pick_opts(alt))
		if not loc then
			if c.pending:peek() ~= nil then
				c.pending:set(nil)
			end
			return false
		end
		local snap = Target.snapshot_point(i, p, cx, cy, selected())
		local target = p.node
		local tb = target.bounds
		local badge = if p.index > 1
			then Target.badge(i, target)
			else { kind = "Screen", name = Target.name(i, target) }
		placed += 1
		c.pending:set({
			n = placed,
			kind = "point",
			lx = lx,
			ly = ly,
			cx = cx,
			cy = cy,
			loc = loc,
			snap = snap,
			target = Target.text(snap),
			rect = { x = tb[1], y = tb[2], w = tb[3], h = tb[4] },
			badge = badge,
		})
		return true
	end

	-- A zone dragged on the Canvas: the draft pin at its top right corner.
	function c.place_zone(lx: number, ly: number, r: any): boolean
		local i = ix()
		local z = Target.zone(i, r)
		if not z or z.rect[3] < 1 or z.rect[4] < 1 then
			if c.pending:peek() ~= nil then
				c.pending:set(nil)
			end
			return false
		end
		local snap = Target.snapshot_zone(i, z, selected())
		local sb = z.screen.bounds
		local zr = z.rect
		local px, py = zr[1] + zr[3], zr[2]
		placed += 1
		c.pending:set({
			n = placed,
			kind = "zone",
			lx = lx,
			ly = ly,
			cx = px,
			cy = py,
			loc = { screen = z.screen.id, x = px - sb[1], y = py - sb[2], zone = snap.zone },
			snap = snap,
			target = Target.text(snap),
			rect = { x = zr[1], y = zr[2], w = zr[3], h = zr[4] },
			count = z.count,
		})
		return true
	end

	-- ── the Canvas's pointer ────────────────────────────────────────────

	local function in_entry(lx: number, ly: number): boolean
		local z = c.entry_box
		return c.pending:peek() ~= nil and z.w > 0 and lx >= z.x and ly >= z.y and lx <= z.x + z.w and ly <= z.y + z.h
	end

	-- Primary press with the tool armed: panel points (lx, ly), Canvas units
	-- (cx, cy). Nothing is placed until the release (a click) or a drag.
	function c.press(lx: number, ly: number, cx: number, cy: number, alt: boolean?): boolean
		if in_entry(lx, ly) then
			c.gesture = nil
			return true
		end
		c.gesture = { lx = lx, ly = ly, cx = cx, cy = cy, alt = alt == true, dragging = false }
		return true
	end

	-- The pointer moved with the button held.
	function c.drag(lx: number, ly: number, cx: number, cy: number)
		local g = c.gesture
		if not g then
			return
		end
		if not g.dragging then
			if math.abs(lx - g.lx) < M.DRAG_THRESHOLD and math.abs(ly - g.ly) < M.DRAG_THRESHOLD then
				return
			end
			g.dragging = true
			if c.hover:peek() ~= nil then
				c.hover:set(nil)
			end
		end
		local r = rect_of(g.cx, g.cy, cx, cy)
		local z = Target.zone(ix(), r)
		r.count = if z then z.count else 0
		c.marquee:set(r)
	end

	-- The button came up: a click places on its target, a drag on its zone.
	function c.release(lx: number, ly: number, cx: number, cy: number): boolean
		local g = c.gesture
		c.gesture = nil
		if not g then
			return false
		end
		if g.dragging then
			if c.marquee:peek() ~= nil then
				c.marquee:set(nil)
			end
			return c.place_zone(lx, ly, rect_of(g.cx, g.cy, cx, cy))
		end
		return c.place_point(g.lx, g.ly, g.cx, g.cy, g.alt)
	end

	-- The Canvas's keys: C arms or disarms, Escape cancels a drag, then the
	-- draft and the tool. Typing keeps its own.
	function c.key(k: any): boolean
		if k.editing then
			return false
		end
		local key = k.key
		if (key == "c" or key == "C") and not k.cmd and not k.ctrl and not k.meta and not k.alt and not k.shift then
			c.toggle()
			return true
		end
		if key == "Escape" and (tool:peek() == M.TOOL or c.pending:peek() ~= nil) then
			if c.gesture and c.gesture.dragging then
				c.clear_marks() -- (the zone being drawn goes; the tool stays)
				return true
			end
			c.cancel()
			return true
		end
		return false
	end
	c.hook = { press = c.press, drag = c.drag, release = c.release, hover = c.hover_at, key = c.key }

	-- ── the board ───────────────────────────────────────────────────────

	local function board_mod(): any?
		return if o.board then o.board() else load_board()
	end

	-- Queue one thread for the agents' bundled revision. True when queued.
	function c.queue(item: any): boolean
		local did = o.did and o.did()
		if type(did) ~= "string" or type(item) ~= "table" or type(item.id) ~= "string" then
			return false
		end
		local board = board_mod()
		if type(board) ~= "table" or type(board.add) ~= "function" then
			return false
		end
		local ok, r = pcall(board.add, did, M.item(item))
		return ok and r ~= false
	end
	-- The Queue action of a comment already there.
	function c.queue_thread(t: any)
		toast(if c.queue(t) then "Queued for revision" else "Couldn't queue this comment")
	end

	-- A newly saved comment: `board.saved(source, sessionId?, note)` (it
	-- queues, or sends when auto-send is on), else `board.add`.
	function c.saved(item: any): boolean
		local board = board_mod()
		if type(board) == "table" and type(board.saved) == "function" then
			local did = o.did and o.did()
			local source = o.source or (if type(did) == "string" then { did = did } else nil)
			if type(source) ~= "table" or type(item) ~= "table" or type(item.id) ~= "string" then
				return false
			end
			local ok, r = pcall(board.saved, source, c.session(), M.item(item))
			return ok and r ~= false
		end
		return c.queue(item)
	end

	-- Auto-send for this board and chat (false where board.luau has none).
	function c.auto(): boolean
		local board = board_mod()
		local did = o.did and o.did()
		if type(board) ~= "table" or type(board.auto) ~= "function" or type(did) ~= "string" then
			return false
		end
		local ok, on = pcall(board.auto, did, c.session())
		return ok and on == true
	end
	function c.toggle_auto()
		local board = board_mod()
		local did = o.did and o.did()
		if type(board) ~= "table" or type(board.toggle) ~= "function" or type(did) ~= "string" then
			toast "Auto-send isn't available here"
			return
		end
		local ok = pcall(board.toggle, did, c.session())
		if not ok then
			toast "Couldn't change auto-send"
		end
	end
	-- The menu's subtitle: where auto-sent comments go.
	function c.auto_where(): string
		return if c.session() then "This chat" else "Design agent"
	end

	-- Enter in the entry: save the comment with its snapshot, then hand it on.
	function c.post(text: string)
		local p = c.pending:peek()
		local words = trim(text or "")
		if not p or words == "" or c.busy then
			return
		end
		if not o.comment then
			toast "Comments aren't available here"
			return
		end
		local loc = p.loc
		c.busy = true
		local args: any = {
			action = "add",
			screen = loc.screen,
			x = loc.x,
			y = loc.y,
			node = loc.node,
			nx = loc.nx,
			ny = loc.ny,
			text = words,
			target = p.target,
			zone = if loc.zone then table.clone(loc.zone) else nil,
		}
		o.comment(args, function(ok: boolean, r: any)
			c.busy = false
			if not (ok and type(r) == "table" and type(r.id) == "string") then
				toast "Comment not saved"
				return
			end
			local note = {
				id = r.id,
				n = r.n,
				number = r.number,
				node = loc.node,
				screen = loc.screen,
				text = words,
				x = loc.x,
				y = loc.y,
				target = p.target,
				zone = args.zone,
			}
			if not c.saved(note) then
				toast "Saved, not queued"
			end
			if c.pending:peek() == p then
				c.restore()
				focus()
			end
		end)
	end

	-- ── drawing ─────────────────────────────────────────────────────────

	-- Canvas point → overlay point at the current view (follows pans and
	-- zooms); without a view, `fallback` (the press's panel point).
	function c.to_overlay(cx: number, cy: number, fx: number?, fy: number?): (number, number)
		local v = o.view and o.view() or nil
		if v and type(v.zoom) == "number" then
			return v.x + cx * v.zoom, v.y + cy * v.zoom
		end
		return fx or cx, fy or cy
	end
	function c.point(p: any): (number, number)
		return c.to_overlay(p.cx, p.cy, p.lx, p.ly)
	end
	-- Canvas rect → overlay { x, y, w, h }.
	function c.rect_on_overlay(r: any): any
		local v = o.view and o.view() or nil
		local z = if v and type(v.zoom) == "number" then v.zoom else 1
		local x, y = c.to_overlay(r.x, r.y)
		return { x = x, y = y, w = r.w * z, h = r.h * z }
	end

	-- Where the entry goes for draft `p` (overlay points), in a layer of
	-- `s = { w, h }`: under a small target, lined up with its left edge (its
	-- badge stays visible above it), above the badge where there's no room
	-- below; beside the pin for a large target or a Screen.
	function c.entry_at(p: any, s: any?): (number, number)
		local w = if s and s.w > 0 then s.w else 1e9
		local h = if s and s.h > 0 then s.h else 1e9
		local eh = math.max(c.entry_box.h, 42)
		if p.rect then
			local r = c.rect_on_overlay(p.rect)
			if r.h <= M.ENTRY_BELOW_MAX_H then
				local ex = math.clamp(r.x, 8, math.max(8, w - M.ENTRY_W - 8))
				local ey = r.y + r.h + 8
				if ey + eh > h - 8 then
					ey = r.y - 22 - 6 - eh
				end
				if ey >= 8 then
					return ex, ey
				end
			end
		end
		local x, y = c.point(p)
		local ex = x + M.PIN / 2 + 6
		if ex + M.ENTRY_W > w - 8 then
			ex = x - M.PIN / 2 - 6 - M.ENTRY_W
		end
		return math.max(8, ex), math.clamp(y - M.PIN - 4, 8, math.max(8, h - 80))
	end

	-- An outline over a Canvas rect (`get()` → rect or nil), optional corner
	-- handles, and a badge above it (`label()` → { kind, name } or nil).
	local function outline(L: any, id: string, get: () -> any?, handles: boolean, label: () -> any?): Node
		local Look = require("./look")
		local function box(): any
			local r = get()
			return if r then c.rect_on_overlay(r) else { x = -9999, y = -9999, w = 0, h = 0 }
		end
		local kids: any = {
			id = id,
			absolute = true,
			left = function(): number
				return box().x
			end,
			top = function(): number
				return box().y
			end,
			w = function(): number
				return math.max(1, box().w)
			end,
			h = function(): number
				return math.max(1, box().h)
			end,
			border = if handles then 1.5 else 2,
			border_color = L.accent,
			bg = if handles then (L.accent_soft or "#3B82F61F") else nil,
			pointer_events = "none",
			opacity = function(): number
				return if get() then 1 else 0
			end,
		}
		if handles then
			for _, corner in { { "left", "top" }, { "right", "top" }, { "left", "bottom" }, { "right", "bottom" } } do
				table.insert(
					kids,
					ui.div({
						absolute = true,
						[corner[1]] = -4,
						[corner[2]] = -4,
						w = 7,
						h = 7,
						bg = "#FFFFFF",
						border = 1.5,
						border_color = L.accent,
						pointer_events = "none",
					})
				)
			end
		end
		-- The badge: type (dimmed) and name, above the top left corner. It
		-- sizes to its words (the name clipped in Luau: a truncating text in
		-- a row with no width of its own measured zero and showed nothing).
		table.insert(
			kids,
			ui.row({
				absolute = true,
				left = -1,
				top = -22,
				h = 18,
				px = 6,
				gap = 5,
				items = "center",
				rounded = 4,
				bg = L.accent,
				pointer_events = "none",
				ui.text({
					function(): string
						local b = label()
						return if b then b.kind else ""
					end,
					text_size = 11,
					font = Look.UI,
					color = "#FFFFFF",
					opacity = 0.72,
					shrink = 0,
				}),
				ui.text({
					function(): string
						local b = label()
						return if b and b.name then (Target.snippet(b.name, M.BADGE_CHARS) or "") else ""
					end,
					text_size = 11,
					weight = 600,
					font = Look.UI,
					color = "#FFFFFF",
					shrink = 0,
				}),
			})
		)
		return ui.div(kids)
	end

	local function zone_label(r: any?): any?
		if not r then
			return nil
		end
		local n = r.count or 0
		return { kind = "Zone", name = if n == 1 then "1 layer" else `{n} layers` }
	end

	-- The marks and the draft pin with its entry, for the shell's layer over
	-- the Canvas. `size()` → { w, h } of that layer.
	function c.layer(L: any, size: (() -> any)?): Node
		local Look = require("./look")
		local inside = require("./comments_ui").inside
		-- (another tool picked meanwhile: the draft and the marks go)
		ui.effect(function()
			if tool:get() ~= M.TOOL then
				if c.pending:peek() ~= nil then
					c.pending:set(nil)
					c.draft = ""
				end
				c.clear_marks()
			end
		end)
		local function entry_pos(): (number, number)
			local cur = c.pending:get()
			if not cur then
				return -9999, -9999
			end
			return c.entry_at(cur, if size then size() else nil)
		end
		return ui.div({
			id = "pin-tool-layer",
			absolute = true,
			left = 0,
			top = 0,
			right = 0,
			bottom = 0,
			pointer_events = "none",
			-- What a click would target (hidden while drafting or dragging).
			outline(
				L,
				"pin-tool-hover",
				function(): any?
					if c.pending:get() ~= nil or c.marquee:get() ~= nil then
						return nil
					end
					local h = c.hover:get()
					return if h then h.rect else nil
				end,
				false,
				function(): any?
					return c.hover:get()
				end
			),
			-- The zone being drawn.
			outline(
				L,
				"pin-tool-marquee",
				function(): any?
					return c.marquee:get()
				end,
				true,
				function(): any?
					return zone_label(c.marquee:get())
				end
			),
			-- The draft's target: its layer, or its zone with handles.
			outline(
				L,
				"pin-tool-target",
				function(): any?
					local p = c.pending:get()
					return if p and p.kind == "point" then p.rect else nil
				end,
				false,
				function(): any?
					local p = c.pending:get()
					return if p then p.badge else nil
				end
			),
			outline(
				L,
				"pin-tool-zone",
				function(): any?
					local p = c.pending:get()
					return if p and p.kind == "zone" then p.rect else nil
				end,
				true,
				function(): any?
					local p = c.pending:get()
					return if p and p.kind == "zone" then zone_label(p) else nil
				end
			),
			ui.presence(function(): string
				local p = c.pending:get()
				return if p then `pin{p.n}` else "none"
			end, function(which: string): Node
				c.entry_box.w, c.entry_box.h = 0, 0
				local p = c.pending:peek()
				if which == "none" or not p then
					return ui.div({})
				end
				local function at(): (number, number)
					local cur = c.pending:get()
					return c.point(cur or p)
				end
				return ui.component(function(): Node
					local text = ui.use_state(c.draft)
					return ui.div({
						absolute = true,
						left = 0,
						top = 0,
						right = 0,
						bottom = 0,
						pointer_events = "none",
						ui.div({
							id = "pin-tool-new-pin",
							absolute = true,
							left = function(): number
								local x = at()
								return x - M.PIN / 2
							end,
							top = function(): number
								local _, y = at()
								return y - M.PIN
							end,
							w = M.PIN,
							h = M.PIN,
							corners = { tl = M.PIN / 2, tr = M.PIN / 2, br = M.PIN / 2, bl = 3 },
							border = 2,
							border_color = "#FFFFFF",
							bg = L.accent,
							shadow = { y = 2, blur = 6, color = "#00000059" },
							pointer_events = "none",
						}),
						ui.div({
							id = "pin-tool-entry",
							role = "dialog",
							label = "New comment",
							absolute = true,
							left = function(): number
								local x, y = entry_pos()
								c.entry_box.x, c.entry_box.y = x, y
								return x
							end,
							top = function(): number
								local _, y = entry_pos()
								return y
							end,
							on_resize = function(s: { w: number, h: number })
								c.entry_box.w, c.entry_box.h = s.w, s.h
							end,
							w = M.ENTRY_W,
							p = 6,
							rounded = 10,
							bg = L.panel_solid or L.card,
							border = 1,
							border_color = L.border,
							shadow = { y = 6, blur = 20, color = L.shadow or "#00000040" },
							on_press = inside,
							ui.textarea({
								id = "pin-tool-text",
								label = if p.kind == "zone" then "Comment on zone" else "New comment",
								w_full = true,
								h = 30,
								value = function(): string
									return text:get()
								end,
								placeholder = "Add a comment",
								placeholder_color = L.faint,
								on_change = function(t: string)
									text:set(t)
									c.draft = t
								end,
								on_key = function(k: any): boolean?
									if k.key == "Enter" and not k.shift then
										c.post(text:peek())
										return true
									elseif k.key == "Escape" then
										c.cancel()
										return true
									end
									return nil
								end,
								on_mount = function(e: any)
									e:focus()
								end,
								wrap = true,
								px = 8,
								py = 6,
								rounded = 7,
								border = 0,
								bg = L.field,
								focus = { outline = 1, outline_color = L.accent, bg = L.field_active },
								text_size = 12,
								font = Look.UI,
								color = L.fg,
							}),
						}),
					})
				end)({})
			end, { absolute = true, left = 0, top = 0, right = 0, bottom = 0 }),
		})
	end

	-- The rail button's context menu (secondary click), returned straight to
	-- the button's `context_menu`: "Auto-send comments" with a check while on
	-- (board.auto, reactive) and where they go below it; choosing it calls
	-- board.toggle and keeps the menu open.
	function c.menu_items(L: any, Kit: any): { Node }
		local Look = require("./look")
		return {
			ui.menu_item({
				id = "pin-tool-auto-send",
				label = "Auto-send comments",
				checked = function(): boolean
					return c.auto()
				end,
				keep_open = true,
				on_click = c.toggle_auto,
				h = 40,
				px = 8,
				rounded = 6,
				hover = { bg = L.pop_hl },
				ui.row({
					w_full = true,
					h = 40,
					gap = 8,
					items = "center",
					ui.div({
						w = 13,
						shrink = 0,
						color = L.fg,
						opacity = function(): number
							return if c.auto() then 1 else 0
						end,
						Kit.icon("check", 13),
					}),
					ui.column({
						grow = 1,
						gap = 1,
						ui.text({ "Auto-send comments", text_size = 12, color = L.fg_strong or L.fg, font = Look.UI }),
						ui.text({
							function(): string
								return c.auto_where()
							end,
							text_size = 11,
							color = L.faint,
							font = Look.UI,
						}),
					}),
				}),
			}),
		}
	end
	-- The context menu's panel, as the board's own menu looks.
	function c.menu_style(L: any, Kit: any): any
		local st = Kit.pop_style(L)
		st.w = 220
		return st
	end

	return c
end

return M
