--!nonstrict
-- Editor controls (lane 06): what the palette rows, keys, inspector sections
-- and shell hooks of tab/ext/p06_editor_controls.luau share, kept free of UI
-- so tests run it under plain luau.
--   - Hide UI (audit 038): one reversible focus state per editor. Panels read
--     it through gate() and the islands through the shell's wrap, so leaving
--     it shows exactly the layout that was there, and no panel preference is
--     written while hidden.
--   - Eyedropper (039): a sampled colour replaces the top solid or gradient
--     fill of each selected layer, else its stroke's, else is added as a
--     fill (one undo step), as the reference editor does; with nothing selected it is copied.
--   - Sticky notes (053): first-class notes (a frame with `note = true`),
--     the format's eight colours, a custom colour, Draft message (the chat's
--     message box; the person sends it).
--   - Metadata (054): the source, tag, link, data-* and photo credit an
--     imported layer carries, readable and removable.
--   - Shortcuts index (037): every palette action with keys lands in the
--     keyboard reference, so new actions are discoverable there too.

local M = {}

-- ── Hide UI ──────────────────────────────────────────────────────────────

-- One focus state per editor source (weak keys: a closed tab's goes away).
local focus_of = setmetatable({}, { __mode = "k" })

-- `make(initial)`: a state constructor (ui.use_state / a test double).
function M.focus(source: any, make: ((v: boolean) -> any)?): any
	local f = focus_of[source]
	if f == nil then
		if make then
			f = make(false)
		else
			local v = false
			local subs = {}
			f = {
				get = function(_self)
					return v
				end,
				peek = function(_self)
					return v
				end,
				set = function(_self, nv)
					v = nv == true
					for _, s in subs do
						s(v)
					end
				end,
			}
		end
		focus_of[source] = f
	end
	return f
end

-- A panel's open state seen through the focus state: hidden while focused;
-- showing or hiding it by hand leaves focus first, so the rest of the
-- layout comes back too.
function M.gate(open: any, focus: any): any
	return {
		get = function(_self: any): boolean
			if focus:get() then
				return false
			end
			return open:get()
		end,
		peek = function(_self: any): boolean
			if focus:peek() then
				return false
			end
			return open:peek()
		end,
		set = function(_self: any, v: boolean)
			if focus:peek() then
				focus:set(false)
			end
			open:set(v)
		end,
	}
end

function M.toggle_focus(source: any): boolean
	local f = M.focus(source)
	local on = not f:peek()
	f:set(on)
	return on
end

-- ── paints ───────────────────────────────────────────────────────────────

local function paints(v: any): { any }
	if v == nil then
		return {}
	elseif type(v) == "table" and v[1] ~= nil then
		return table.clone(v)
	elseif type(v) == "table" and next(v) == nil then
		return {}
	end
	return { v }
end

local function pack(l: { any }): any
	if #l == 0 then
		return nil
	elseif #l == 1 then
		return l[1]
	end
	return l
end

-- A paint the eyedropper may replace: solid colours (also token-bound ones)
-- and gradients; never images, shaders or unknown kinds.
local function replaceable(p: any): boolean
	if type(p) == "string" then
		return true
	end
	if type(p) ~= "table" then
		return false
	end
	return p.type == "color" or p.type == "solid" or p.type == "gradient" or p.type == "linear" or p.type == "radial" or p.type == "angular"
end

local function top_replaceable(l: { any }): number?
	for i = #l, 1, -1 do
		if replaceable(l[i]) then
			return i
		end
	end
	return nil
end

local function solid(old: any, hex: string): any
	if type(old) == "table" and (old.enabled == false or old.blendMode ~= nil or old.opacity ~= nil) then
		return { type = "color", color = hex, enabled = old.enabled, blendMode = old.blendMode, opacity = old.opacity }
	end
	return hex
end

-- "#a1b2c3", "a1b2c3", "#abc", "#a1b2c3ff" → "#A1B2C3" (alpha kept when not
-- opaque); nil for anything else.
function M.hex(v: any): string?
	if type(v) ~= "string" then
		return nil
	end
	local s = string.upper((string.gsub(v, "^%s*#?", "")))
	s = string.gsub(s, "%s+$", "")
	if string.match(s, "^%x%x%x$") then
		s = string.gsub(s, "(%x)", "%1%1")
	elseif string.match(s, "^%x%x%x%x$") then
		s = string.gsub(s, "(%x)", "%1%1")
	end
	if string.match(s, "^%x%x%x%x%x%x$") then
		return "#" .. s
	elseif string.match(s, "^%x%x%x%x%x%x%x%x$") then
		if string.sub(s, 7, 8) == "FF" then
			return "#" .. string.sub(s, 1, 6)
		end
		return "#" .. s
	end
	return nil
end

-- What the eyedropper does to these layers ({ id, node }): edit ops and a
-- count, or nil ops when none can take a colour (then the colour is copied).
function M.eyedrop_ops(items: { any }, hex: string): ({ any }?, number)
	local ops = {}
	for _, it in items do
		local n = it.node or {}
		local t = n.type
		local fills = paints(n.fill)
		local fi = top_replaceable(fills)
		if fi then
			fills[fi] = solid(fills[fi], hex)
			table.insert(ops, { op = "update", id = it.id, props = { fill = pack(fills) } })
		else
			local st = n.stroke
			local sp = if type(st) == "table" then paints(st.fill) else {}
			local si = top_replaceable(sp)
			if si then
				sp[si] = solid(sp[si], hex)
				local ns = table.clone(st)
				ns.fill = pack(sp)
				table.insert(ops, { op = "update", id = it.id, props = { stroke = ns } })
			elseif t ~= nil then
				table.insert(fills, hex)
				table.insert(ops, { op = "update", id = it.id, props = { fill = pack(fills) } })
			end
		end
	end
	if #ops == 0 then
		return nil, 0
	end
	return ops, #ops
end

-- ── sticky notes ─────────────────────────────────────────────────────────

M.NOTE_COLORS = {
	{ name = "Yellow", color = "#FEE484" },
	{ name = "Orange", color = "#FFCC98" },
	{ name = "Coral", color = "#FFBEB2" },
	{ name = "Pink", color = "#FDC0D7" },
	{ name = "Purple", color = "#DCC5F9" },
	{ name = "Blue", color = "#AEDEFF" },
	{ name = "Green", color = "#B3EBBD" },
	{ name = "Gray", color = "#DBDEE1" },
}
M.NOTE_DEFAULT = "#FEE484"
M.NOTE_W, M.NOTE_H = 250, 219
M.NOTE_TEXT = "#1F2937"

-- A new note, `w`×`h` (the format's 250×219 for a click).
function M.note_node(w: number?, h: number?, color: string?): any
	return {
		type = "frame",
		name = "Note",
		note = true,
		width = math.max(40, math.floor((w or M.NOTE_W) + 0.5)),
		height = math.max(40, math.floor((h or M.NOTE_H) + 0.5)),
		fill = M.hex(color) or M.NOTE_DEFAULT,
		cornerRadius = 4,
		layout = "vertical",
		padding = 12,
		clip = true,
		children = {
			{ type = "text", name = "content", content = "", fill = M.NOTE_TEXT, fontSize = 14, lineHeight = 1.4, textGrowth = "fixed-width", width = "fill_container" },
		},
	}
end

-- Where a note drawn by the tool goes: the dragged rectangle, or the format's
-- 250×219 centred on a click.
function M.note_place(dragged: boolean, x: number, y: number, w: number, h: number): (number, number, number, number)
	if dragged and w >= 8 and h >= 8 then
		return x, y, w, h
	end
	return x - M.NOTE_W / 2, y - M.NOTE_H / 2, M.NOTE_W, M.NOTE_H
end

function M.is_note(node: any): boolean
	return type(node) == "table" and node.type == "frame" and node.note == true
end

-- The note's colour as file reads it (its fill, or yellow).
function M.note_color(node: any): string
	local f = if type(node) == "table" then node.fill else nil
	if type(f) == "table" and f.type == "color" then
		f = f.color
	end
	return M.hex(f) or M.NOTE_DEFAULT
end

-- The note's words: its "content" text child, else its first text.
function M.note_text(node: any): string?
	if type(node) ~= "table" then
		return nil
	end
	local first = nil
	for _, c in (if type(node.children) == "table" then node.children else {}) do
		if type(c) == "table" and c.type == "text" and type(c.content) == "string" then
			if c.name == "content" then
				return c.content
			end
			first = first or c.content
		end
	end
	return first
end

-- What Draft message puts in the message box, or nil when the note is empty
-- (file sends a note only when it has non-space text).
function M.note_prompt(node: any, design: string?): string?
	local t = M.note_text(node)
	if t == nil or not string.find(t, "%S") then
		return nil
	end
	t = string.gsub(t, "^%s+", "")
	t = string.gsub(t, "%s+$", "")
	if #t > 8000 then
		t = string.sub(t, 1, 8000)
	end
	local where = if type(node.name) == "string" and node.name ~= "" and node.name ~= "Note" then ` “{node.name}”` else ""
	local id = if type(node.id) == "string" then ` ({node.id})` else ""
	local d = if design and design ~= "" then ` in {design}` else ""
	return `{t}\n\nFrom sticky note{where}{id}{d}.`
end

-- ── metadata ─────────────────────────────────────────────────────────────

local KNOWN_META = { type = true, sourceUrl = true, tag = true, htmlId = true, href = true, vu = true, author = true, link = true }

local function host(url: string): string
	return string.match(url, "^%a[%w+.-]*://([^/?#]+)") or url
end

-- Only http(s) addresses become links; anything else shows as text.
function M.safe_url(v: any): string?
	if type(v) ~= "string" or #v > 2048 then
		return nil
	end
	if string.match(v, "^[Hh][Tt][Tt][Pp][Ss]?://[^%s]+$") then
		return v
	end
	return nil
end

-- Resolves a relative href against the source page (enough for display:
-- absolute, root-relative and same-folder forms).
function M.resolve(href: string, base: string?): string?
	if M.safe_url(href) then
		return href
	end
	if not base or not M.safe_url(base) then
		return nil
	end
	local origin = string.match(base, "^(%a[%w+.-]*://[^/?#]+)")
	if string.sub(href, 1, 2) == "//" then
		return M.safe_url((string.match(base, "^(%a[%w+.-]*:)") or "https:") .. href)
	elseif string.sub(href, 1, 1) == "/" then
		return M.safe_url(origin .. href)
	elseif string.match(href, "^[%a][%w+.-]*:") then
		return nil -- (javascript:, mailto:, data: … never become links)
	end
	local dir = string.match(base, "^(.*/)[^/]*$") or (origin .. "/")
	if #dir < #origin + 1 then
		dir = origin .. "/"
	end
	return M.safe_url(dir .. href)
end

local function kebab(k: string): string
	return "data-" .. string.lower((string.gsub(k, "(%u)", "-%1")))
end

-- The rows the Metadata section shows: { label, value, url? }, the format's order
-- (Source, Tag, Link, then data-* keys), or a photo credit. Empty when
-- there is nothing to show.
function M.meta_rows(md: any): { any }
	local rows = {}
	if type(md) ~= "table" then
		return rows
	end
	if md.type == "unsplash" then
		local url = M.safe_url(md.link)
		if type(md.author) == "string" and md.author ~= "" then
			table.insert(rows, { label = "Photo", value = `{md.author} on Unsplash`, url = url, credit = true })
		end
		return rows
	end
	local src = if type(md.sourceUrl) == "string" then md.sourceUrl else nil
	if src then
		table.insert(rows, { label = "Source", value = host(src), url = M.safe_url(src), full = src })
	end
	if type(md.tag) == "string" and md.tag ~= "" then
		local v = md.tag
		if type(md.htmlId) == "string" and md.htmlId ~= "" then
			v = `{v} #{md.htmlId}`
		end
		table.insert(rows, { label = "Tag", value = v })
	end
	if type(md.href) == "string" and md.href ~= "" then
		table.insert(rows, { label = "Link", value = md.href, url = M.resolve(md.href, src), full = md.href })
	end
	local extra = {}
	for k, v in md do
		if type(k) == "string" and not KNOWN_META[k] and (type(v) == "string" or type(v) == "number" or type(v) == "boolean") then
			table.insert(extra, k)
		end
	end
	table.sort(extra)
	for _, k in extra do
		table.insert(rows, { label = kebab(k), value = tostring(md[k]) })
	end
	if #rows == 0 and type(md.type) == "string" and md.type ~= "zeron" then
		table.insert(rows, { label = "Kind", value = md.type })
	end
	return rows
end

-- The address Copy source link copies: the source page, else the link.
function M.meta_link(md: any): string?
	if type(md) ~= "table" then
		return nil
	end
	if md.type == "unsplash" then
		return M.safe_url(md.link)
	end
	return M.safe_url(md.sourceUrl) or (if type(md.href) == "string" then M.resolve(md.href, md.sourceUrl) else nil)
end

-- The metadata without what the person removed: nil when only Vu's private
-- part (metadata.vu, round-trip data for the file format) would be left out; that part
-- is always kept.
function M.meta_without(md: any): any
	if type(md) ~= "table" then
		return nil
	end
	if type(md.vu) == "table" then
		return { type = "zeron", vu = md.vu }
	end
	return nil
end

function M.has_meta(md: any): boolean
	return #M.meta_rows(md) > 0
end

-- ── the keyboard reference ───────────────────────────────────────────────

local function keys_text(keys: any): string
	return if type(keys) == "table" then table.concat(keys, "+") else ""
end

-- `groups` (the sheet's tabs) plus every palette action with keys that the
-- sheet does not list yet, by section, in a "Commands" tab: new actions
-- from any lane are indexed without editing the sheet.
function M.index(groups: { any }, actions: { any }): { any }
	local seen: { [string]: boolean } = {}
	local label_by_keys: { [string]: string } = {}
	for _, g in groups do
		for _, s in g.sections or {} do
			for _, r in s.rows or {} do
				seen[string.lower(r.label) .. "\0" .. keys_text(r.keys)] = true
				local kt = keys_text(r.keys)
				label_by_keys[kt] = label_by_keys[kt] or string.lower(r.label)
			end
		end
	end
	local by_section, order = {}, {}
	for _, a in actions do
		if type(a) == "table" and type(a.label) == "string" and type(a.keys) == "table" and #a.keys > 0 then
			local k = keys_text(a.keys)
			local key = string.lower(a.label) .. "\0" .. k
			local same_key = label_by_keys[k]
			if not seen[key] and not (same_key and string.find(string.lower(a.label), same_key, 1, true)) then
				seen[key] = true
				local sec = if type(a.section) == "string" then a.section else "Design Lab"
				if not by_section[sec] then
					by_section[sec] = {}
					table.insert(order, sec)
				end
				table.insert(by_section[sec], { label = a.label, keys = a.keys })
			end
		end
	end
	if #order == 0 then
		return groups
	end
	local out = table.clone(groups)
	local sections = {}
	for _, sec in order do
		table.insert(sections, { title = sec, rows = by_section[sec] })
	end
	table.insert(out, { name = "Commands", sections = sections })
	return out
end

return M
