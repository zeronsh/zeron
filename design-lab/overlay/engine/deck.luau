--!nonstrict
-- Slides (lane 23, audit 152-154): a deck read from a Design's top-level
-- frames, as version 2.0.2's slides manager reads its page's frames, with an
-- order of its own so reordering slides never changes layer paint order.
--
-- Stored in the Design (saved and undone with it, the step's `rest` part):
--   doc.slides = { order = { frame id, ... }, skip = { [frame id] = true } }
-- Frames missing from `order` follow in document order; ids that no longer
-- name a slide frame are ignored when read and dropped when written.
--
-- A slide frame: a top-level `frame` that is not a Component (`reusable`),
-- not a linked library root (`linked`, lane 14) and not hidden (`enabled =
-- false`). Pages (lane 02): `root.page` names its page; missing or unknown
-- means the first page. "page" scope lists one page's slides, "document"
-- scope every page in page order, each page's slides in deck order.
--
-- Pure: no `zeron`, no `ui`. Used by the service (engine/deck_service.luau)
-- and the tab (tab/slides.luau, through `require("../engine/deck")`).
local M = {}

M.MAX = 2000

local function list(v: any): { any }
	return if type(v) == "table" then v else {}
end

local function is_null(v: any): boolean
	return v == "__null" or (type(v) == "table" and v.__null == true)
end

-- The Design's pages: `doc.pages` when lane 02 materialized it, else the
-- implicit single page.
function M.pages(doc: any): { any }
	local out = {}
	local seen = {}
	for _, p in list(doc and doc.pages) do
		if type(p) == "table" and type(p.id) == "string" and not seen[p.id] then
			seen[p.id] = true
			table.insert(out, { id = p.id, name = if type(p.name) == "string" and p.name ~= "" then p.name else p.id })
		end
	end
	if #out == 0 then
		out[1] = { id = "page", name = "Page 1" }
	end
	return out
end

function M.page_of(doc: any, root: any, pages: { any }?): string
	local ps = pages or M.pages(doc)
	local want = type(root) == "table" and root.page or nil
	if type(want) == "string" then
		for _, p in ps do
			if p.id == want then
				return want
			end
		end
	end
	return ps[1].id
end

function M.is_slide(n: any): boolean
	return type(n) == "table"
		and n.type == "frame"
		and n.reusable ~= true
		and n.linked == nil
		and n.enabled ~= false
		and type(n.id) == "string"
end

local function num(v: any, d: number): number
	return if type(v) == "number" and v == v then v else d
end

-- Every slide frame in document order: { id, name, w, h, page }.
function M.frames(doc: any): { any }
	local pages = M.pages(doc)
	local out = {}
	for _, n in list(doc and doc.children) do
		if M.is_slide(n) then
			table.insert(out, {
				id = n.id,
				name = if type(n.name) == "string" and n.name ~= "" then n.name else "Frame",
				w = math.max(num(n.width, 0), 0),
				h = math.max(num(n.height, 0), 0),
				page = M.page_of(doc, n, pages),
			})
		end
	end
	return out
end

-- The stored settings, read leniently.
function M.stored(doc: any): ({ string }, { [string]: boolean })
	local s = doc and doc.slides
	local order, skip = {}, {}
	if type(s) == "table" then
		for _, id in list(s.order) do
			if type(id) == "string" then
				table.insert(order, id)
			end
		end
		if type(s.skip) == "table" then
			for k, v in s.skip do
				if type(k) == "string" and v == true then
					skip[k] = true
				elseif type(k) == "number" and type(v) == "string" then
					skip[v] = true
				end
			end
		end
	end
	return order, skip
end

-- Every slide in deck order (all pages, pages not grouped):
-- { id, name, w, h, page, skip }.
function M.ordered(doc: any): { any }
	local frames = M.frames(doc)
	local by = {}
	for _, f in frames do
		by[f.id] = f
	end
	local order, skip = M.stored(doc)
	local out, used = {}, {}
	for _, id in order do
		local f = by[id]
		if f and not used[id] then
			used[id] = true
			table.insert(out, f)
		end
	end
	for _, f in frames do
		if not used[f.id] then
			used[f.id] = true
			table.insert(out, f)
		end
	end
	for _, f in out do
		f.skip = skip[f.id] == true
	end
	return out
end

-- The deck for a scope: `{ page = id }` (one page; nil = the first page) or
-- "document" (every page in page order). `opts.all` keeps skipped slides
-- (the panel shows them dimmed); otherwise they are left out (Present, PDF).
-- Each entry gains `index` (1-based within the result), `page_name` and
-- `number`: its place when presenting (skipped slides have none), the
-- presenter's counter and the PDF page label.
function M.deck(doc: any, scope: any, opts: any?): { any }
	local all = opts and opts.all == true
	local pages = M.pages(doc)
	local names = {}
	for _, p in pages do
		names[p.id] = p.name
	end
	local ordered = M.ordered(doc)
	local want: string? = nil
	if scope ~= "document" then
		local p = type(scope) == "table" and scope.page or nil
		want = if type(p) == "string" and names[p] then p else pages[1].id
	end
	local out = {}
	for _, p in pages do
		if want == nil or p.id == want then
			for _, f in ordered do
				if f.page == p.id and (all or not f.skip) then
					f.page_name = names[f.page]
					table.insert(out, f)
				end
			end
		end
	end
	local n = 0
	for i, f in out do
		f.index = i
		if f.skip then
			f.number = nil
		else
			n += 1
			f.number = n
		end
	end
	return out
end

-- The slides `ids` names, kept in deck order (a selection made in any
-- order exports in deck order, as the format's "Export selected slides").
function M.pick(deck: { any }, ids: { string }?): { any }
	if not ids or #ids == 0 then
		return deck
	end
	local want = {}
	for _, id in ids do
		want[id] = true
	end
	local out = {}
	for _, f in deck do
		if want[f.id] then
			table.insert(out, f)
		end
	end
	return out
end

-- The next slide from `id` by `step` (+1 / -1) in `deck`, wrapping as the format's
-- getAdjacentSlide does; an unknown id gives the first.
function M.adjacent(deck: { any }, id: string?, step: number): any?
	local n = #deck
	if n == 0 then
		return nil
	end
	for i, f in deck do
		if f.id == id then
			return deck[((i - 1 + step) % n) + 1]
		end
	end
	return deck[1]
end

-- The presenter's keys (linear, as the format's presentation mode: no links are
-- followed and prototype starts are untouched). Returns "go" and the slide
-- number to show (wrapping), "zoom", "close", or nil for keys it leaves alone.
M.NEXT_KEYS = { ArrowRight = true, ArrowDown = true, PageDown = true, [" "] = true, Space = true, Enter = true, n = true, N = true }
M.PREV_KEYS = { ArrowLeft = true, ArrowUp = true, PageUp = true, Backspace = true, p = true, P = true }

function M.present_key(key: string, at: number, n: number): (string?, number?)
	if key == "Escape" then
		return "close", nil
	elseif key == "f" or key == "F" or key == "0" then
		return "zoom", nil
	end
	local target = nil
	if M.NEXT_KEYS[key] then
		target = at + 1
	elseif M.PREV_KEYS[key] then
		target = at - 1
	elseif key == "Home" then
		target = 1
	elseif key == "End" then
		target = n
	end
	if target == nil then
		return nil, nil
	end
	if n <= 0 then
		return "go", nil
	end
	return "go", ((target - 1) % n) + 1
end

-- A full deck order with `ids` moved before `before` (nil = after the last
-- slide, the end). The moved ids keep their deck order.
function M.moved(doc: any, ids: { string }, before: string?): { string }
	local cur = M.ordered(doc)
	local moving, set = {}, {}
	local by = {}
	for _, f in cur do
		by[f.id] = f
	end
	for _, id in ids do
		if by[id] then
			set[id] = true
		end
	end
	-- (the moved slides keep their order in the deck, as a multi-selection drag)
	for _, f in cur do
		if set[f.id] then
			table.insert(moving, f.id)
		end
	end
	local rest = {}
	for _, f in cur do
		if not set[f.id] then
			table.insert(rest, f.id)
		end
	end
	local at = #rest + 1
	if type(before) == "string" and not set[before] then
		at = table.find(rest, before) or at
	end
	for k, id in moving do
		table.insert(rest, at + k - 1, id)
	end
	return rest
end

-- A clean `doc.slides` from what an op asks, or an error message.
-- op: { order = { ids } } replaces the order; { move = { ids }, before = id? }
-- moves; { skip = { [id] = bool } | { ids }, value? } sets skipping;
-- { reset = true } clears it. Several keys apply in that order.
function M.apply(doc: any, op: any): (any?, string?)
	if type(op) ~= "table" then
		return nil, "slides takes { order } | { move, before } | { skip } | { reset = true }"
	end
	local frames = M.frames(doc)
	local valid = {}
	for _, f in frames do
		valid[f.id] = true
	end
	local order, skip = M.stored(doc)
	if op.reset == true or is_null(op.slides) then
		order, skip = {}, {}
	end
	if op.order ~= nil then
		if type(op.order) ~= "table" then
			return nil, "slides order is a list of frame ids"
		end
		local seen = {}
		local next_order = {}
		for i, id in op.order do
			if type(i) ~= "number" or type(id) ~= "string" then
				return nil, "slides order is a list of frame ids"
			end
			if not valid[id] then
				return nil, `"{id}" is not a slide (a visible top-level frame that is not a component)`
			end
			if seen[id] then
				return nil, `"{id}" is twice in the slides order`
			end
			seen[id] = true
			table.insert(next_order, id)
		end
		if #next_order > M.MAX then
			return nil, `at most {M.MAX} slides`
		end
		order = next_order
	end
	if op.move ~= nil then
		if type(op.move) ~= "table" or #op.move == 0 then
			return nil, "slides move is a nonempty list of frame ids"
		end
		for _, id in op.move do
			if type(id) ~= "string" or not valid[id] then
				return nil, `"{tostring(id)}" is not a slide`
			end
		end
		if op.before ~= nil and not is_null(op.before) and (type(op.before) ~= "string" or not valid[op.before]) then
			return nil, `"{tostring(op.before)}" is not a slide to move before`
		end
		local tmp = { children = list(doc and doc.children), pages = doc and doc.pages, slides = { order = order, skip = skip } }
		order = M.moved(tmp, op.move, if type(op.before) == "string" then op.before else nil)
	end
	if op.skip ~= nil then
		if type(op.skip) ~= "table" then
			return nil, "slides skip is { [id] = true|false } or a list of ids"
		end
		local value = op.value ~= false
		for k, v in op.skip do
			local id, on
			if type(k) == "number" then
				id, on = v, value
			else
				id, on = k, v == true
			end
			if type(id) ~= "string" or not valid[id] then
				return nil, `"{tostring(id)}" is not a slide to skip`
			end
			skip[id] = if on then true else nil
		end
	end
	-- Only what still names a slide is kept; an empty setting is no setting.
	local clean_order = {}
	local seen = {}
	for _, id in order do
		if valid[id] and not seen[id] then
			seen[id] = true
			table.insert(clean_order, id)
		end
	end
	-- The order stored only differs from document order when it says so.
	local same = #clean_order == 0
	if not same then
		local doc_order = {}
		for _, f in frames do
			table.insert(doc_order, f.id)
		end
		same = #clean_order == #doc_order
		if same then
			for i, id in clean_order do
				if doc_order[i] ~= id then
					same = false
					break
				end
			end
		end
	end
	local clean_skip = {}
	local any_skip = false
	for id in skip do
		if valid[id] then
			clean_skip[id] = true
			any_skip = true
		end
	end
	if same and not any_skip then
		return "__null", nil
	end
	local out: any = {}
	if not same then
		out.order = clean_order
	end
	if any_skip then
		out.skip = clean_skip
	end
	return out, nil
end

-- For engine/ops.luau: RUN.slides(draft, op).
function M.run(draft: any, op: any)
	local doc = draft.d.doc
	local value, err = M.apply(doc, op)
	if err then
		draft:fail(err)
		return
	end
	doc.slides = if value == "__null" then nil else value
	draft.slides_changed = true
end

-- What the service and agents get: the deck as plain rows.
function M.summary(doc: any, scope: any, opts: any?): any
	local deck = M.deck(doc, scope, { all = true })
	local rows = {}
	local shown = 0
	for _, f in deck do
		if not f.skip then
			shown += 1
		end
		table.insert(rows, { id = f.id, name = f.name, w = f.w, h = f.h, page = f.page, page_name = f.page_name, skip = f.skip or nil, index = f.index, number = f.number })
	end
	return { slides = rows, count = #rows, shown = shown, pages = M.pages(doc) }
end

return M
