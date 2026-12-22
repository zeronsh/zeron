--!nonstrict
-- Slides (lane 23, audit 152-154), as version 2.0.2's Slides sidebar and
-- presentation: the Design's top-level frames as a deck with its own order
-- (engine/deck.luau), so reordering slides leaves layer order alone.
--
--   Slides.Panel { L, source, api }          the left panel's Slides tab
--   Slides.Presenter { L, source, api }      the full-tab presentation (mounted by the shell)
--   Slides.present(source, from?)            starts presenting (selected slide, else the first)
--   Slides.export_pdf(o)                     every slide, or the selected ones, in deck order
--
-- The deck comes from the service (`slides`), asked again when the roots
-- change. Edits are `edit` calls with { op = "slides" }: one undo step each.
-- Scope: "page" (the current page, lane 02) or "document" (every page).
local ui = require("./pointer").ui
local Draw = require("./draw")
local Kit = require("./kit")
local Look = require("./look")
local Deck = require("../engine/deck")

local M = {}

M.ROW_THUMB_H = 92
M.PAD = 40
M.BAR_H = 44
M.PREFETCH = 1

local zeron_lib: any = nil
function M.service(): any
	if M._service then
		return M._service
	end
	if not zeron_lib then
		zeron_lib = require("../zeron")("design-lab")
	end
	return zeron_lib.service()
end

local function toast(title: string, body: string?, tone: string?)
	local ok, Toast = pcall(function() return require("./toast") end)
	if ok and Toast and Toast.show then
		Toast.show({ title = title, body = body, tone = tone })
	end
end
M.toast = toast

-- Shared per Design (the panel, the palette, the presenter).
function M.states(source: any): any
	local did = source.did or "design"
	local cache = M._states or {}
	M._states = cache
	if cache[did] then
		return cache[did]
	end
	local s = {
		deck = ui.state(`design.{did}.slides.deck`, nil :: any),
		scope = ui.state(`design.{did}.slides.scope`, "page"),
		page = ui.state(`design.{did}.slides.page`, nil :: any),
		present = ui.state(`design.{did}.slides.present`, nil :: any),
		zoom = ui.state("design.slides.zoom", "fit"),
		busy = ui.state(`design.{did}.slides.busy`, ""),
	}
	cache[did] = s
	return s
end

-- The current page: lane 02's tab state when the source has one, else the
-- page the service remembers for this window, else the first.
function M.current_page(source: any): string?
	local p = source.page
	if type(p) == "table" and type(p.peek) == "function" then
		local v = p:peek()
		if type(v) == "string" then
			return v
		end
	end
	return M.states(source).page:peek()
end

local pending: { [string]: boolean } = {}
function M.refresh(source: any, done: ((any) -> ())?)
	local st = M.states(source)
	local did = source.did
	if not did then
		return
	end
	local scope = st.scope:peek()
	local args = { did = did, scope = scope, page = M.current_page(source) }
	M.service():call("slides", args):after(function(r: any)
		pending[did] = nil
		if type(r) == "table" and type(r.slides) == "table" then
			st.deck:set(r)
			if done then
				done(r)
			end
		end
	end, function(err: any)
		pending[did] = nil
		toast("Slides couldn't load", tostring(err), "danger")
	end)
end

-- Once per change burst: many roots arrive in one frame while a Design opens.
function M.refresh_soon(source: any)
	local did = source.did
	if not did or pending[did] then
		return
	end
	pending[did] = true
	ui.after(80, function()
		if pending[did] then
			M.refresh(source)
		end
	end)
end

function M.page_view(source: any)
	local st = M.states(source)
	M.service():call("page_view", { did = source.did }):after(function(r: any)
		if type(r) == "table" and type(r.current) == "string" and st.page:peek() ~= r.current then
			st.page:set(r.current)
			M.refresh(source)
		end
	end, function() end)
end

function M.edit(source: any, op: any, label: string, done: (() -> ())?)
	op.op = "slides"
	source.edit({ op }, label, {
		done = function(ok: boolean, res: any)
			if not ok then
				toast(`{label} failed`, tostring(res), "danger")
			end
			M.refresh(source)
			if done then
				done()
			end
		end,
	})
end

-- The deck's rows (all, skipped ones too) and those that present.
function M.rows(source: any): { any }
	local d = M.states(source).deck:peek()
	return if type(d) == "table" and type(d.slides) == "table" then d.slides else {}
end

function M.shown(rows: { any }): { any }
	local out = {}
	for _, r in rows do
		if not r.skip then
			table.insert(out, r)
		end
	end
	return out
end

-- The selected slides in deck order, or {} when the selection holds none.
function M.selected(source: any, rows: { any }?): { any }
	local ids = source.selection and source.selection:peek() or {}
	local picked = Deck.pick(rows or M.rows(source), ids)
	return if #ids > 0 then picked else {}
end

-- ── drawing a slide ─────────────────────────────────────────────────────

-- The root item list for a slide: the board's when loaded, else asked for.
local fetched: { [string]: any } = {}
function M.root_of(source: any, id: string): any?
	for _, r in source.roots:peek() do
		if r.id == id and r.nodes and #r.nodes > 0 then
			return r
		end
	end
	local key = (source.did or "") .. "/" .. id
	return fetched[key]
end

function M.fetch(source: any, id: string, done: (any?) -> ())
	local have = M.root_of(source, id)
	if have then
		done(have)
		return
	end
	if not source.variant_root then
		done(nil)
		return
	end
	local key = (source.did or "") .. "/" .. id
	source.variant_root(id, {}, function(root: any?)
		if root and root.nodes then
			fetched[key] = root
		end
		done(root)
	end)
end

-- A view that fits box `b` in `w`×`h` with `pad`, at most `max` zoom.
function M.fit_view(b: any, w: number, h: number, pad: number, max: number?): any
	local iw, ih = math.max(w - pad * 2, 1), math.max(h - pad * 2, 1)
	local zoom = math.min(iw / math.max(b.w, 1), ih / math.max(b.h, 1), max or math.huge)
	return { x = w / 2 - (b.x + b.w / 2) * zoom, y = h / 2 - (b.y + b.h / 2) * zoom, zoom = zoom }
end

-- Actual size: 1:1, centred across, from the top when taller than the stage.
function M.actual_view(b: any, w: number, h: number, pad: number): any
	local y = if b.h + pad * 2 <= h then h / 2 - (b.y + b.h / 2) else pad - b.y
	return { x = w / 2 - (b.x + b.w / 2), y = y, zoom = 1 }
end

local function box_of(root: any): any?
	local it = root and root.nodes and root.nodes[1]
	return it and it.box
end

local function thumb(L: any, source: any, row: any): Node
	return ui.component(function(): Node
		local size = ui.use_state({ w = 0 })
		local root = ui.use_state(M.root_of(source, row.id))
		if not root:peek() then
			M.fetch(source, row.id, function(r: any?)
				if r then
					root:set(r)
				end
			end)
		end
		local aspect = if row.w > 0 and row.h > 0 then row.h / row.w else 9 / 16
		local function h(): number
			return math.clamp(math.floor(math.max(size:get().w, 1) * aspect), 40, M.ROW_THUMB_H * 2)
		end
		return ui.div {
			w_full = true,
			h = h,
			rounded = 6,
			bg = L.field,
			overflow = "hidden",
			on_resize = function(s: { w: number, h: number })
				if math.abs(size:peek().w - s.w) >= 1 then
					size:set({ w = s.w })
				end
			end,
			ui.show(function(): boolean
				return size:get().w > 0 and root:get() ~= nil
			end, ui.canvas {
				w_full = true,
				h = h,
				view = function(): any
					local r = root:get()
					local b = box_of(r) or { x = 0, y = 0, w = row.w, h = row.h }
					return M.fit_view(b, size:get().w, h(), 0)
				end,
				draw = function(cv: Canvas)
					local r = root:peek()
					if r and r.nodes then
						-- (the board's own items: the latest drawing with each roots change)
						local cur = M.root_of(source, row.id) or r
						Draw.draw_root(cv, { nodes = table.move(cur.nodes, 1, #cur.nodes, 1, {}) })
					end
				end,
			}),
		}
	end)({})
end

-- ── the panel ──────────────────────────────────────────────────────────

local function head_btn(L: any, id: string, label: string, icon: string, fn: () -> (), primary: boolean?): Node
	return Kit.button(L, { id = id, label = label, icon = icon, kind = if primary then "primary" else "secondary", on_click = fn, grow = if primary then 1 else nil })
end

function M.Panel(props: { L: any, source: any, api: () -> any }): Node
	local L, source, api = props.L, props.source, props.api
	local st = M.states(source)
	local drop = ui.use_state(nil :: any)
	local version = ui.use_state(0)
	-- The deck follows every change of the roots (a frame added, renamed,
	-- resized or reordered, an undo of a slide move).
	ui.effect(function()
		local _ = source.roots:get()
		local _s = st.scope:get()
		M.refresh_soon(source)
	end)
	if source.page and type(source.page.get) == "function" then
		ui.effect(function()
			local _ = source.page:get()
			M.refresh_soon(source)
		end)
	else
		M.page_view(source)
	end
	local rows = ui.computed(function(): { any }
		local d = st.deck:get()
		return if type(d) == "table" and type(d.slides) == "table" then d.slides else {}
	end)
	local multi = ui.computed(function(): boolean
		local d = st.deck:get()
		return type(d) == "table" and type(d.pages) == "table" and #d.pages > 1
	end)
	local sel_count = ui.computed(function(): number
		local ids = source.selection:get() or {}
		return #Deck.pick(rows:get(), ids) * (if #ids > 0 then 1 else 0)
	end)

	local function select(id: string)
		source.selection:set({ id })
		if source.select then
			source.select({ id })
		end
		local a = api()
		if a and a.zoom_to_root then
			a.zoom_to_root(id)
		end
	end

	local function move(id: string, step: number)
		local list = rows:peek()
		local i = nil
		for k, r in list do
			if r.id == id then
				i = k
			end
		end
		if not i then
			return
		end
		local j = i + step
		if j < 1 or j > #list then
			return
		end
		local before = if step < 0 then list[j].id elseif list[j + 1] then list[j + 1].id else nil
		M.edit(source, { move = { id }, before = before }, if step < 0 then "Move slide up" else "Move slide down")
	end

	local function row_node(r: any): Node
		local function on_sel(): boolean
			local ids = source.selection:get() or {}
			return table.find(ids, r.id) ~= nil
		end
		return ui.column {
			id = `slide-row-{r.id}`,
			w_full = true,
			gap = 4,
			p = 6,
			rounded = 8,
			focusable = true,
			focus = { outline = 0, bg = L.hover },
			cursor = "pointer",
			opacity = if r.skip then 0.45 else 1,
			bg = function(): string
				return if on_sel() then L.row_sel else "#00000000"
			end,
			hover = { bg = L.hover },
			border = 1,
			border_color = "#00000000",
			on_click = function(e: any)
				if e and (e.shift or e.cmd) then
					local ids = table.clone(source.selection:peek() or {})
					local at = table.find(ids, r.id)
					if at then
						table.remove(ids, at)
					else
						table.insert(ids, r.id)
					end
					source.selection:set(ids)
					if source.select then
						source.select(ids)
					end
					return
				end
				select(r.id)
			end,
			on_double_click = function()
				M.present(source, r.id)
			end,
			on_key = function(k: any): boolean?
				if k.editing then
					return nil
				end
				if k.alt and (k.key == "ArrowUp" or k.key == "ArrowDown") then
					move(r.id, if k.key == "ArrowUp" then -1 else 1)
					return true
				elseif k.key == "Enter" then
					M.present(source, r.id)
					return true
				elseif k.key == " " or k.key == "Space" then
					M.edit(source, { skip = { r.id }, value = not r.skip }, if r.skip then "Show slide" else "Skip slide")
					return true
				end
				return nil
			end,
			on_drag = function(): any
				return { slide = r.id }
			end,
			drop_when = function(p: any): boolean
				return type(p) == "table" and p.slide ~= nil and p.slide ~= r.id
			end,
			on_drag_over = function(_p: any, e: any)
				local h = (e and e.h) or (M.ROW_THUMB_H + 30)
				local where = if (e and e.local_y or 0) < h / 2 then "before" else "after"
				local d = drop:peek()
				if not d or d.id ~= r.id or d.where ~= where then
					drop:set({ id = r.id, where = where })
				end
			end,
			on_drag_leave = function()
				drop:set(nil)
			end,
			on_drop = function(p: any)
				local d = drop:peek()
				drop:set(nil)
				if not d or type(p) ~= "table" or not p.slide then
					return
				end
				local list = rows:peek()
				local before = r.id
				if d.where == "after" then
					before = nil
					for k, x in list do
						if x.id == r.id and list[k + 1] then
							before = list[k + 1].id
							if before == p.slide then
								before = if list[k + 2] then list[k + 2].id else nil
							end
						end
					end
				end
				M.edit(source, { move = { p.slide }, before = before }, "Move slide")
			end,
			ui.show(function(): boolean
				local d = drop:get()
				return d ~= nil and d.id == r.id and d.where == "before"
			end, ui.div { w_full = true, h = 2, rounded = 1, bg = L.accent }),
			ui.row {
				w_full = true,
				gap = 6,
				items = "start",
				ui.text { if r.number then tostring(r.number) else "", text_size = 11, color = L.muted, font = Look.UI, w = 18, shrink = 0, tabular = true, mt = 2 },
				ui.column {
					grow = 1,
					min_w = 0,
					gap = 4,
					thumb(L, source, r),
					ui.row {
						w_full = true,
						gap = 4,
						items = "center",
						ui.text { r.name, text_size = 12, color = L.fg, font = Look.UI, truncate = true, grow = 1, min_w = 0 },
						if st.scope:peek() == "document" and r.page_name then ui.div {
							px = 6,
							h = 18,
							rounded = 4,
							bg = L.field,
							items = "center",
							shrink = 0,
							max_w = 90,
							ui.text { r.page_name, text_size = 11, color = L.muted, font = Look.UI, truncate = true, min_w = 0 },
						} else ui.div {},
						Kit.icon_btn(L, {
							id = `slide-skip-{r.id}`,
							icon = if r.skip then "eyeOff" else "eye",
							label = if r.skip then "Show in presentation" else "Skip in presentation",
							on_click = function()
								M.edit(source, { skip = { r.id }, value = not r.skip }, if r.skip then "Show slide" else "Skip slide")
							end,
						}),
					},
				},
			},
			ui.show(function(): boolean
				local d = drop:get()
				return d ~= nil and d.id == r.id and d.where == "after"
			end, ui.div { w_full = true, h = 2, rounded = 1, bg = L.accent }),
		}
	end

	local head = ui.column {
		w_full = true,
		gap = 6,
		shrink = 0,
		ui.show(function(): boolean
			return multi:get()
		end, Kit.seg(L, {
			value = function(): string
				return st.scope:get()
			end,
			options = { { value = "page", label = "This page", tip = "Slides on this page" }, { value = "document", label = "All pages", tip = "Slides on every page" } },
			commit = function(v: string)
				st.scope:set(v)
				M.refresh(source)
			end,
		})),
		ui.row {
			w_full = true,
			gap = 6,
			head_btn(L, "slides-present", "Present", "play", function()
				M.present(source, nil)
			end, true),
			ui.presence(function(): string
				return if sel_count:get() > 0 then `sel{sel_count:get()}` else "all"
			end, function(which: string): Node
				local n = sel_count:peek()
				local label = if which == "all" then "Export PDF" else `Export {n} as PDF`
				return Kit.button(L, {
					id = "slides-pdf",
					label = label,
					icon = "download",
					on_click = function()
						M.export_pdf({ source = source, api = api, selected = which ~= "all" })
					end,
				})
			end),
		},
		ui.text {
			function(): string
				return st.busy:get()
			end,
			text_size = 11,
			color = L.muted,
			font = Look.UI,
			truncate = true,
		},
	}

	local body = ui.presence(function(): string
		local list = rows:get()
		local _ = version:get()
		if st.deck:get() == nil then
			return "loading"
		end
		if #list == 0 then
			return "empty"
		end
		local keys = {}
		for _, r in list do
			table.insert(keys, `{r.id}:{r.skip and 1 or 0}:{r.name}:{r.index}:{r.number}:{r.w}x{r.h}`)
		end
		return table.concat(keys, "|") .. "|" .. st.scope:get()
	end, function(which: string): Node
		if which == "loading" then
			return ui.div { w_full = true, h = 40 }
		elseif which == "empty" then
			return Kit.empty(L, { icon = "frame", title = "No frames yet", body = "Frames on this page become slides." })
		end
		local col: any = { w_full = true, gap = 2 }
		for _, r in rows:peek() do
			table.insert(col, row_node(r))
		end
		return ui.column(col)
	end, { w_full = true })

	return ui.column {
		id = "slides-panel",
		w_full = true,
		grow = 1,
		min_h = 0,
		gap = 6,
		pt = 8,
		px = 8,
		head,
		ui.scroll { id = "slides-list", w_full = true, grow = 1, min_h = 0, pb = 8, body },
	}
end

-- ── presenting ──────────────────────────────────────────────────────────

-- Starts the presentation from `from` (a slide id), else the selected slide
-- when it is one, else the first; as the reference editor, with no frames it says so.
function M.present(source: any, from: string?)
	local st = M.states(source)
	M.refresh(source, function(r: any)
		local shown = M.shown(r.slides)
		if #shown == 0 then
			toast("Create a frame to start a presentation")
			return
		end
		local start = shown[1].id
		local want = from
		if not want then
			for _, id in source.selection:peek() or {} do
				for _, s in shown do
					if s.id == id then
						want = id
					end
				end
				if want then
					break
				end
			end
		end
		for _, s in shown do
			if s.id == want then
				start = want
			end
		end
		local n = (st.present:peek() and st.present:peek().n or 0) + 1
		st.present:set({ start = start, n = n, deck = shown })
	end)
end

function M.Presenter(props: { L: any, source: any, api: () -> any, on_close: (() -> ())? }): Node
	local source = props.source
	local st = M.states(source)
	local D = Look.of(true)
	local p = st.present:peek()
	local deck = p and p.deck or {}
	local first = 1
	for i, s in deck do
		if s.id == p.start then
			first = i
		end
	end
	local at = ui.use_state(first)
	local stage = ui.use_state({ w = 0, h = 0 })
	local roots = ui.use_state({} :: { [string]: any })
	local root_el: any = nil

	local function want(i: number)
		local s = deck[i]
		if not s or roots:peek()[s.id] then
			return
		end
		M.fetch(source, s.id, function(r: any?)
			if r then
				local m = table.clone(roots:peek())
				m[s.id] = r
				roots:set(m)
			end
		end)
	end
	local function load_around()
		local i = at:peek()
		want(i)
		for k = 1, M.PREFETCH do
			want(((i - 1 + k) % #deck) + 1)
			want(((i - 1 - k) % #deck) + 1)
		end
	end
	load_around()

	local function close()
		local s = deck[at:peek()]
		st.present:set(nil)
		if s then
			source.selection:set({ s.id })
			if source.select then
				source.select({ s.id })
			end
		end
		if props.on_close then
			props.on_close()
		end
		local a = props.api()
		if a and a.focus then
			a.focus()
		end
	end
	local function go(i: number)
		if #deck == 0 then
			return
		end
		at:set(((i - 1) % #deck) + 1)
		load_around()
	end
	local function step(k: number)
		go(at:peek() + k)
	end
	local function toggle_zoom()
		st.zoom:set(if st.zoom:peek() == "fit" then "actual" else "fit")
	end
	M._presenting = { step = step, go = go, close = close, toggle_zoom = toggle_zoom, at = at, deck = deck }

	local function on_key(k: any): boolean?
		local what, i = Deck.present_key(tostring(k.key), at:peek(), #deck)
		if what == "close" then
			close()
		elseif what == "zoom" then
			toggle_zoom()
		elseif what == "go" then
			if i then
				go(i)
			end
		else
			return nil
		end
		return true
	end

	local function bar_btn(id: string, label: string, icon: string, fn: () -> (), keys: string): Node
		return ui.button {
			id = id,
			label = label,
			tooltip = Kit.tip(D, `{label}  {keys}`),
			tooltip_placement = { side = "bottom", offset = 8 },
			h = 28,
			min_w = 28,
			px = 6,
			gap = 6,
			rounded = 8,
			border = 0,
			items = "center",
			justify = "center",
			bg = "#00000000",
			hover = { bg = D.hover },
			focus = { outline = 0 },
			color = D.muted,
			on_click = fn,
			Kit.icon(icon, 14),
		}
	end

	local function current(): (any?, any?)
		local s = deck[at:get()]
		if not s then
			return nil, nil
		end
		return s, roots:get()[s.id]
	end

	local function view(): any
		local s, r = current()
		local sz = stage:get()
		local b = box_of(r) or { x = 0, y = 0, w = s and s.w or 1, h = s and s.h or 1 }
		if st.zoom:get() == "actual" then
			return M.actual_view(b, sz.w, sz.h, M.PAD)
		end
		return M.fit_view(b, sz.w, sz.h, M.PAD)
	end

	return ui.column {
		id = "slides-presenter",
		absolute = true,
		left = 0,
		top = 0,
		right = 0,
		bottom = 0,
		z = 50, -- (over the editor's own overlays, as Play)
		role = "dialog",
		label = "Presentation",
		bg = "#000000",
		color = D.fg,
		font = Look.UI,
		focusable = true,
		focus = { outline = 0 },
		on_mount = function(el: any)
			root_el = el
			el:focus()
		end,
		on_key = on_key,
		-- The bar on top, as in Play's compact bar.
		ui.row {
			id = "slides-bar",
			w_full = true,
			h = M.BAR_H,
			shrink = 0,
			px = 12,
			gap = 6,
			items = "center",
			bg = D.canvas,
			border_sides = { 0, 0, 1, 0 },
			border_color = D.border,
			Kit.icon("play", 14, D.accent),
			ui.text {
				function(): string
					local s = deck[at:get()]
					return if s then s.name else ""
				end,
				id = "slides-title",
				text_size = 12,
				weight = 500,
				font = Look.UI,
				color = D.fg,
				grow = 1,
				truncate = true,
				min_w = 0,
			},
			bar_btn("slides-prev", "Previous slide", "chevLeft", function()
				step(-1)
			end, "Left"),
			ui.text {
				function(): string
					return `{at:get()} / {#deck}`
				end,
				id = "slides-counter",
				text_size = 12,
				font = Look.UI,
				color = D.muted,
				tabular = true,
				shrink = 0,
			},
			bar_btn("slides-next", "Next slide", "chevRight", function()
				step(1)
			end, "Right"),
			ui.button {
				id = "slides-zoom",
				label = "Fit or actual size",
				tooltip = Kit.tip(D, "Fit or actual size  F"),
				tooltip_placement = { side = "bottom", offset = 8 },
				h = 28,
				px = 8,
				rounded = 8,
				border = 0,
				items = "center",
				bg = "#00000000",
				hover = { bg = D.hover },
				focus = { outline = 0 },
				on_click = toggle_zoom,
				ui.text {
					function(): string
						return if st.zoom:get() == "fit" then "Fit" else "100%"
					end,
					text_size = 12,
					weight = 500,
					font = Look.UI,
					color = D.fg,
				},
			},
			bar_btn("slides-exit", "Exit presentation", "x", close, "Esc"),
		},
		ui.div {
			id = "slides-stage",
			w_full = true,
			grow = 1,
			min_h = 0,
			overflow = "hidden",
			on_click = function()
				if root_el then
					root_el:focus()
				end
			end,
			on_resize = function(s: { w: number, h: number })
				local now = stage:peek()
				if math.abs(now.w - s.w) >= 1 or math.abs(now.h - s.h) >= 1 then
					stage:set({ w = s.w, h = s.h })
				end
			end,
			ui.presence(function(): string
				local s, r = current()
				if not s then
					return "none"
				end
				return if r then `slide:{s.id}` else `wait:{s.id}`
			end, function(which: string): Node
				if string.sub(which, 1, 5) ~= "slide" then
					return ui.div {
						w_full = true,
						h_full = true,
						items = "center",
						justify = "center",
						ui.text { if which == "none" then "" else "Loading", text_size = 13, color = D.muted, font = Look.UI },
					}
				end
				local s, _ = current()
				return ui.canvas {
					id = "slides-canvas",
					w_full = true,
					h_full = true,
					view = view,
					draw = function(cv: Canvas)
						local r = roots:peek()[s.id]
						local cur = M.root_of(source, s.id) or r
						if cur and cur.nodes then
							Draw.draw_root(cv, { nodes = table.move(cur.nodes, 1, #cur.nodes, 1, {}) })
						end
					end,
				}
			end, { absolute = true, left = 0, top = 0, right = 0, bottom = 0 }),
		},
	}
end

-- The shell's mount: the presenter over the editor while presenting.
function M.Mount(props: { L: any, source: any, api: () -> any }): Node
	local st = M.states(props.source)
	return ui.show(function(): boolean
		return st.present:get() ~= nil
	end, ui.presence(function(): string
		local p = st.present:get()
		return if p then `present{p.n}` else "none"
	end, function(which: string): Node
		if which == "none" then
			return ui.div {}
		end
		return ui.component(function(): Node
			return M.Presenter(props)
		end)({})
	end, { absolute = true, left = 0, top = 0, right = 0, bottom = 0 }))
end

-- ── PDF ─────────────────────────────────────────────────────────────────

-- (pure parts in tab/slides_pdf.luau, tested headless)
local SlidesPdf = require("./slides_pdf")
M.labels = SlidesPdf.labels
M.write_pdf = SlidesPdf.write_pdf

-- Every slide shown in the scope, or the selected ones (o.selected), in
-- deck order, one page each at its own size. Lane 22's vector writer
-- (tab/vx_export.luau) when the plugin has it, else JPEG pages.
function M.export_pdf(o: { source: any, api: () -> any, selected: boolean?, ctx: any? })
	local source = o.source
	local st = M.states(source)
	M.refresh(source, function(r: any)
		local rows = r.slides
		local picked = if o.selected then M.selected(source, rows) else M.shown(rows)
		if #picked == 0 then
			toast(if o.selected then "Select slides to export" else "No slides to export")
			return
		end
		local ids, names = {}, {}
		for _, s in picked do
			table.insert(ids, s.id)
			table.insert(names, s.name)
		end
		local title = "Slides"
		ui.task(function()
			st.busy:set(`Exporting {#ids} slide{if #ids == 1 then "" else "s"}`)
			local ok, err = pcall(function()
				local okv, VX = pcall(function() return require("./vx_export") end)
				if okv and type(VX) == "table" and type(VX.pdf) == "function" then
					local ctx = o.ctx or { source = source, api = o.api, selection = function()
						return source.selection:peek() or {}
					end, toast = toast }
					local res = VX.pdf(ctx, { ids = ids, name = "Slides", title = title, bookmarks = true, labels = M.labels(picked) })
					if type(res) == "table" and res.ok == false then
						error(res.error or "the PDF wasn't written")
					end
					if type(res) == "table" and res.warnings and #res.warnings > 0 then
						toast("Slides exported", tostring(res.warnings[1]))
					elseif type(res) == "table" and res.ok then
						toast(`Exported {res.pages or #ids} slides`)
					end
					return
				end
				local a = o.api()
				if not a or not a.render_layer then
					error("open the board to draw the slides")
				end
				local file = ui.save_file({ title = "Export slides", name = "Slides.pdf", filters = { { "PDF", { "pdf" } } } } :: any):await()
				if not file then
					return
				end
				local Pdf = require("./pdf")
				-- (a zgx that appends pictures to a file itself refuses `append`
				-- without `file`; an older one ignores it)
				local okp, why = pcall(ui.render_canvas, function(_: Canvas) end, { width = 1, height = 1, append = true } :: any)
				local direct = not okp and string.find(tostring(why), "append", 1, true) ~= nil
				local scale = 2
				local pages = {}
				for _, s in picked do
					local okm, size = pcall(a.render_layer, s.id, scale, { measure = true })
					local w = if okm and type(size) == "table" then size.w else s.w
					local h = if okm and type(size) == "table" then size.h else s.h
					table.insert(pages, { id = s.id, name = s.name, w = w, h = h })
				end
				local n = M.write_pdf(pages, {
					Pdf = Pdf,
					write = function(data: any, first: boolean): any
						return ui.write_file(file, data, if first then nil else { append = true } :: any)
					end,
					progress = function(k: number, total: number)
						st.busy:set(`Exporting {k} of {total}`)
					end,
					appended = if direct then function(id: string): any?
						local okd, measured, d = pcall(a.render_layer, id, scale, { measure = true, draw = true })
						if not (okd and measured == true and type(d) == "table" and type(d.draw) == "function") then
							return nil
						end
						return {
							px_w = Pdf.pixels(d.w, scale),
							px_h = Pdf.pixels(d.h, scale),
							append = function(): any
								return ui.render_canvas(d.draw, { width = d.w, height = d.h, scale = scale, x = d.x or 0, y = d.y or 0, format = "jpeg", quality = 90, file = file, append = true } :: any):await()
							end,
						}
					end else nil,
					render = function(id: string): (string?, number, number)
						local promise, size = a.render_layer(id, scale, { format = "jpeg", quality = 90 })
						if not promise then
							error(tostring(size))
						end
						return promise:await(), math.ceil(size.w * scale), math.ceil(size.h * scale)
					end,
				})
				toast(`Exported {n} slide{if n == 1 then "" else "s"}`)
			end)
			st.busy:set("")
			if not ok then
				toast("Slides PDF failed", tostring(err), "danger")
			end
		end)
	end)
end

return M
