--!nonstrict
-- Lane 09 Typography, the Inspector's text controls (audit 061-069).
-- props.luau's Typography section calls:
--   M.family(ctx)  the font field: a searchable picker of every family the
--                  Lab can draw (this document's custom fonts, bundled,
--                  installed, built in), each with its source and licence,
--                  and the missing-font warning;
--   M.rows(ctx)    alignment (left, centre, right, justify; top, middle,
--                  bottom), italic, underline, strikethrough, the link,
--                  variable axes and named styles, and Replace for a font
--                  this computer lacks.
-- Every change is one `update` (one undo step for the whole selection).
-- ctx = { L, Kit, Look, sel, prop, resolve, update, seg, dropdown, sub,
--         lead_icon, source, n }.
local ui = require("./pointer").ui
local zeron = require("../zeron")("design-lab")

local M = {}

-- ── shared state (a window) ───────────────────────────────────────────

M.info = ui.state("lab.type.info", nil :: any) -- the last `type_fonts` answer
M.dialog = ui.state("lab.type.dialog", false) -- the Custom fonts dialog
M.font_open = ui.state("lab.type.font_open", false) -- the font picker (one font field at a time)
M.replace_open = ui.state("lab.type.replace_open", false) -- Replace's picker
M.current = { ids = {}, nodes = {} } -- the selected text, for palette actions
local asked = { did = "", at = -1, version = -1, busy = false }

M.gen = ui.state("lab.type.gen", 0) -- counts `type_fonts` answers
-- What shows `M.info` is built inside a `ui.switch` on the answer count: a
-- keyed `ui.state` read in a component doesn't re-run it, a switch's value
-- does, and a new case is built afresh.
local function live(build: () -> Node): Node
	return ui.switch(function(): string
		return if M.gen:get() % 2 == 0 then "a" else "b"
	end, { a = build, b = build })
end
local function publish(r: any)
	M.info:set(r)
	M.gen:set(M.gen:peek() + 1)
end

function M.refresh(did: string?, force: boolean?)
	if type(did) ~= "string" or did == "" then
		return
	end
	local now = ui.now()
	if asked.busy or (not force and asked.did == did and now - asked.at < 1500) then -- (ms)
		return
	end
	asked.busy, asked.did, asked.at = true, did, now
	zeron.service():call("type_fonts", { did = did }):after(function(r: any)
		asked.busy = false
		if type(r) == "table" then
			publish(r)
		end
	end, function()
		asked.busy = false
	end)
end

function M.set_info(r: any)
	if type(r) == "table" and r.families then
		publish(r)
	end
end

local function lower(s: any): string
	return if type(s) == "string" then string.lower(s) else ""
end

function M.family_info(family: any): any?
	local r = M.info:peek()
	if not r then
		return nil
	end
	local l = lower(family)
	for _, f in r.families or {} do
		if lower(f.family) == l then
			return f
		end
	end
	return nil
end

function M.is_missing(family: any): boolean
	local r = M.info:peek()
	if not r or type(family) ~= "string" then
		return false
	end
	for _, m in r.missing or {} do
		if lower(m.family) == lower(family) then
			return true
		end
	end
	return false
end

-- ── icons not in Kit's set ─────────────────────────────────────────────

local PATHS = {
	italic = '<line x1="19" x2="10" y1="4" y2="4"/><line x1="14" x2="5" y1="20" y2="20"/><line x1="15" x2="9" y1="4" y2="20"/>',
	underline = '<path d="M6 4v6a6 6 0 0 0 12 0V4"/><line x1="4" x2="20" y1="20" y2="20"/>',
	strike = '<path d="M16 4H9a3 3 0 0 0-2.83 4"/><path d="M14 12a4 4 0 0 1 0 8H6"/><line x1="4" x2="20" y1="12" y2="12"/>',
	tleft = '<path d="M21 5H3"/><path d="M15 12H3"/><path d="M17 19H3"/>',
	tcenter = '<path d="M21 5H3"/><path d="M17 12H7"/><path d="M19 19H5"/>',
	tright = '<path d="M21 5H3"/><path d="M21 12H9"/><path d="M21 19H7"/>',
	tjustify = '<path d="M3 5h18"/><path d="M3 12h18"/><path d="M3 19h18"/>',
	vtop = '<path d="M4 3h16"/><path d="M8 8h8"/><path d="M8 13h8"/>',
	vmiddle = '<path d="M8 7h8"/><path d="M4 12h16"/><path d="M8 17h8"/>',
	vbottom = '<path d="M8 11h8"/><path d="M8 16h8"/><path d="M4 21h16"/>',
	upload = '<path d="M12 15V3"/><path d="m7 8 5-5 5 5"/><path d="M5 15v4a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-4"/>',
	variable = '<path d="M4 7h10"/><path d="M4 17h4"/><circle cx="17" cy="7" r="3"/><circle cx="11" cy="17" r="3"/><path d="M20 7h0"/><path d="M14 17h6"/>',
}
function M.icon(name: string, size: number?, color: any?): Node
	local s = size or 14
	return ui.svg {
		code = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">{PATHS[name] or ""}</svg>`,
		w = s,
		h = s,
		tint = color or "currentColor",
		label = "",
	}
end

-- ── the picker ─────────────────────────────────────────────────────────

local FILTERS = {
	{ value = "all", label = "All" },
	{ value = "document", label = "Custom" },
	{ value = "bundled", label = "Bundled" },
	{ value = "installed", label = "Installed" },
}

local function matches(f: any, filter: string, q: string): boolean
	if filter == "document" and f.source ~= "document" then
		return false
	elseif filter == "bundled" and f.source ~= "bundled" and f.source ~= "app" then
		return false
	elseif filter == "installed" and f.source ~= "installed" and f.source ~= "system" then
		return false
	end
	return q == "" or string.find(lower(f.family), q, 1, true) ~= nil
end

local function source_chip(L: any, Look: any, f: any): Node
	local words = ({ document = "Custom", bundled = "Bundled", installed = "Installed", system = "Installed", app = "Zeron" })[f.source] or ""
	return ui.text { words, text_size = 11, color = L.faint, font = Look.UI, shrink = 0 }
end

-- The list: a search field, a filter, families (Enter picks the highlighted
-- one, or the typed name when nothing matches).
function M.Picker(props: any): Node
	local L, Kit, Look = props.L, props.Kit, props.Look
	local q = ui.use_state("")
	local filter = ui.use_state("all")
	local at = ui.use_state(1)
	local function shown(): { any }
		local r = M.info:get()
		local out = {}
		local query = string.lower(q:get())
		for _, f in (if r then r.families else {}) or {} do
			if matches(f, filter:get(), query) then
				table.insert(out, f)
			end
		end
		return out
	end
	local function pick(name: string)
		props.pick(name)
	end
	local function filter_btn(o: any): Node
		return ui.button {
			id = "type-picker-filter-" .. o.value,
			label = o.label .. " fonts",
			h = 24,
			px = 8,
			rounded = 6,
			border = 0,
			items = "center",
			bg = function(): string
				return if filter:get() == o.value then L.field_active else "#00000000"
			end,
			hover = { bg = L.hover },
			on_click = function()
				filter:set(o.value)
				at:set(1)
			end,
			ui.text {
				o.label,
				text_size = 12,
				font = Look.UI,
				color = function(): string
					return if filter:get() == o.value then L.fg else L.faint
				end,
			},
		}
	end
	local filters: any = { w_full = true, h = 28, p = 2, gap = 2, rounded = 8, bg = L.field }
	for _, o in FILTERS do
		table.insert(filters, filter_btn(o))
	end
	local count = 0
	for _, f in (M.info:peek() or {}).families or {} do
		if f.source == "document" then
			count += 1
		end
	end
	return ui.column {
		id = "type-picker",
		w = 240,
		p = 8,
		gap = 6,
		bg = L.panel_solid,
		rounded = 12,
		ui.input {
			id = "type-picker-search",
			label = "Search fonts",
			value = function(): string
				return q:get()
			end,
			on_change = function(t: string)
				q:set(t)
				at:set(1)
			end,
			placeholder = "Search fonts…",
			placeholder_color = L.faint,
			on_mount = function(el: any)
				pcall(function()
					el:focus()
				end)
			end,
			on_key = function(k: any): boolean?
				local list = shown()
				if k.key == "Escape" then
					props.close()
					return true
				elseif k.key == "ArrowDown" then
					at:set(math.min(at:peek() + 1, math.max(#list, 1)))
					return true
				elseif k.key == "ArrowUp" then
					at:set(math.max(at:peek() - 1, 1))
					return true
				elseif k.key == "Enter" then
					local f = list[at:peek()]
					local typed = string.gsub(string.gsub(q:peek(), "^%s+", ""), "%s+$", "")
					if f then
						pick(f.family)
					elseif typed ~= "" then
						pick(typed)
					end
					return true
				end
				return nil
			end,
			w_full = true,
			h = 28,
			px = 8,
			rounded = 8,
			border = 0,
			bg = L.field,
			text_size = 12,
			font = Look.UI,
			color = L.fg,
		},
		ui.row(filters),
		ui.button {
			id = "type-picker-manage",
			label = if count == 0 then "Add custom fonts" else "Manage custom fonts",
			w_full = true,
			h = 28,
			px = 8,
			gap = 6,
			rounded = 8,
			border = 0,
			items = "center",
			bg = L.field,
			hover = { bg = L.field_active },
			color = L.muted,
			on_click = function()
				props.close()
				M.dialog:set(true)
			end,
			M.icon("upload", 14),
			ui.text { if count == 0 then "Add custom fonts" else "Manage custom fonts", text_size = 12, weight = 500, color = L.fg, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
		},
		live(function(): Node
			local list = shown()
			local rows: any = { id = "type-picker-list", w_full = true, max_h = 300, gap = 1 }
			for i = 1, math.min(#list, 200) do
				local f = list[i]
				local current = lower(f.family) == lower(props.value)
				table.insert(rows, ui.button {
					id = "type-font-" .. string.gsub(lower(f.family), "[^%w]+", "-"),
					label = f.family,
					tooltip = Kit.tip(L, (f.label or "") .. (if f.license then "\n" .. f.license else "")),
					w_full = true,
					h = 28,
					min_h = 28,
					px = 8,
					gap = 8,
					rounded = 7,
					border = 0,
					items = "center",
					bg = if at:get() == i then L.hover elseif current then L.accent_soft else "#00000000",
					hover = { bg = L.hover },
					on_click = function()
						pick(f.family)
					end,
					ui.text { f.family, text_size = 12, color = if current then L.accent_fg else L.fg, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
					if f.variable then ui.div { shrink = 0, color = L.faint, M.icon("variable", 12) } else ui.div {},
					source_chip(L, Look, f),
				})
			end
			if #list == 0 then
				table.insert(rows, ui.div { px = 8, py = 6, ui.text { if q:get() ~= "" then "No match. Enter uses the typed name." else "No fonts", text_size = 12, color = L.faint, font = Look.UI, wrap = true, w_full = true } })
			end
			return ui.scroll(rows)
		end),
	}
end

-- Keyboard focus back on the font field (after Replace the row holding the
-- picker's anchor is gone; focus would fall to the panel's first field).
M.family_ref = nil :: any
function M.focus_family()
	ui.after(0, function()
		local r = M.family_ref
		local el = r and r:peek()
		if el then
			pcall(function()
				el:focus({ scroll = false })
			end)
		end
	end)
end

-- The font field: the family's name, a warning when it is missing, the
-- picker on click.
function M.family(ctx: any): Node
	local L, Kit, Look = ctx.L, ctx.Kit, ctx.Look
	local fam, mixed = ctx.prop("fontFamily")
	local bound = type(fam) == "string" and string.sub(fam, 1, 1) == "$"
	local value = if mixed then nil else ctx.resolve(fam or "Geist")
	if type(value) ~= "string" then
		value = "Geist"
	end
	M.refresh(ctx.source and ctx.source.did)
	-- (as props.luau's dropdowns: the popover in a growing div of a full-width
	-- row, so the field spans the section)
	local open = M.font_open
	if open:peek() then -- (a new selection starts closed)
		open:set(false)
	end
	do
		local ref = ui.ref()
		M.family_ref = ref
		local anchor = ui.button {
			id = "type-font-family",
			ref = ref,
			label = "Font",
			tooltip = Kit.tip(L, if bound then `Font ({string.sub(fam, 2)})` else "Font"),
			-- (the Properties island is fixed width; a popover's anchor sizes to
			-- its content, so the field takes the section's width itself)
			w = (Look.RIGHT_W or 272) - 26,
			min_w = 0,
			h = 28,
			pr = 8,
			gap = 6,
			rounded = 8,
			border = 0,
			bg = L.field,
			hover = { bg = L.field_active },
			focus = { outline = 1, outline_color = L.accent },
			items = "center",
			on_click = function()
				M.refresh(ctx.source and ctx.source.did, true)
				open:set(not open:peek())
			end,
			ctx.lead_icon("text"),
			ui.text { if mixed then "Mixed" else value, text_size = 12, color = if bound then L.accent_fg else L.fg, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
			ui.show(function(): boolean
				M.info:get()
				return not mixed and M.is_missing(value)
			end, ui.div { shrink = 0, color = L.warn or L.danger or L.accent_fg, Kit.icon("alert", 13) }),
			ui.div { shrink = 0, color = L.faint, Kit.icon("chevDown", 13) },
		}
		return ui.row { id = "type-family", w_full = true, min_w = 0, ui.div { grow = 1, min_w = 0, ui.popover {
			open = open,
			autofocus = true,
			focus_home = true,
			label = "Fonts",
			placement = { side = "left", align = "start", offset = 18 },
			anchor = anchor,
			w = 240,
			p = 0,
			rounded = 12,
			bg = L.pop,
			border = 1,
			border_color = L.border,
			shadow = L.pop_shadow,
			build = function(): Node
				return M.Picker {
					L = L,
					Kit = Kit,
					Look = Look,
					value = value,
					close = function()
						open:set(false)
					end,
					pick = function(name: string)
						open:set(false)
						ctx.update({ fontFamily = name }, "Font")
					end,
				}
			end,
		} } }
	end
end

-- ── the rows ───────────────────────────────────────────────────────────

local SAFE = { "^https?://[%w%-%.]+", "^mailto:[^%s]+@", "^tel:[%+%d]", "^#[%w%-_]+$" }
function M.safe_link(s: any): boolean
	if type(s) ~= "string" or #s > 2048 or string.find(s, "[%s<>\"]") then
		return false
	end
	for _, p in SAFE do
		if string.find(s, p) then
			return true
		end
	end
	return false
end

-- A pressed-or-not icon toggle on the field track.
local function toggle(L: any, Look: any, id: string, icon: string, label: string, on: boolean, mixed: boolean, fn: () -> ()): Node
	return ui.button {
		id = id,
		label = label,
		grow = 1,
		basis = 0,
		min_w = 0,
		h = 24,
		p = 0,
		rounded = 6,
		border = 0,
		items = "center",
		justify = "center",
		bg = if on then L.field_active else "#00000000",
		hover = { bg = L.hover },
		color = if on then L.fg elseif mixed then L.muted else L.faint,
		on_click = fn,
		M.icon(icon, 14),
	}
end

local AXIS_NAMES = {
	wght = "Weight", wdth = "Width", opsz = "Optical size", slnt = "Slant", ital = "Italic", GRAD = "Grade",
	XTRA = "X transparent", YOPQ = "Y opaque", XOPQ = "X opaque", YTLC = "Y transparent LC", YTUC = "Y transparent UC",
	YTAS = "Y transparent asc", YTDE = "Y transparent desc", YTFI = "Y transparent fig", FILL = "Fill", SOFT = "Softness",
	WONK = "Wonky", CASL = "Casual", CRSV = "Cursive", MONO = "Monospace",
}
M.AXIS_NAMES = AXIS_NAMES
-- Axes the canvas renders (others are kept and exported).
M.PREVIEWED = { wght = true, opsz = true, ital = true, slnt = true }

-- The value of axis `tag` on node `n` (its own coordinate, else what the
-- weight, style or size say, else the axis default).
function M.axis_value(n: any, a: any): number
	local fv = if type(n.fontVariations) == "table" then n.fontVariations else {}
	if type(fv[a.tag]) == "number" then
		return fv[a.tag]
	end
	if a.tag == "wght" then
		local w = n.fontWeight
		w = if type(w) == "number" then w elseif w == "bold" then 700 elseif type(w) == "string" then tonumber(w) else nil
		return math.clamp(w or a.default or 400, math.min(a.start, a["end"]), math.max(a.start, a["end"]))
	elseif a.tag == "ital" then
		return if n.fontStyle == "italic" then 1 else 0
	elseif a.tag == "opsz" and type(n.fontSize) == "number" then
		return math.clamp(n.fontSize, math.min(a.start, a["end"]), math.max(a.start, a["end"]))
	end
	return a.default or a.start
end

-- The props that set axis `tag` to `v` on node `n`.
function M.axis_props(n: any, tag: string, v: number): { [string]: any }
	if tag == "wght" then
		local fv = if type(n.fontVariations) == "table" then table.clone(n.fontVariations) else nil
		if fv then
			fv.wght = nil
		end
		return { fontWeight = math.floor(v + 0.5), fontVariations = if fv and next(fv) then fv elseif fv then "__null" else nil }
	elseif tag == "ital" then
		return { fontStyle = if v >= 0.5 then "italic" else "__null" }
	end
	local fv = if type(n.fontVariations) == "table" then table.clone(n.fontVariations) else {}
	fv[tag] = math.floor(v * 100 + 0.5) / 100
	return { fontVariations = fv }
end

function M.rows(ctx: any): { Node }
	local L, Kit, Look = ctx.L, ctx.Kit, ctx.Look
	local sel = ctx.sel
	local out: { Node } = {}
	M.current.ids, M.current.nodes = {}, {}
	for _, s in sel do
		table.insert(M.current.ids, s.id)
		table.insert(M.current.nodes, s.node)
	end
	M.current.did = ctx.source and ctx.source.did

	-- Alignment: horizontal and vertical side by side.
	local talign = ctx.prop("textAlign")
	local valign = ctx.prop("textAlignVertical")
	local function track(children: { Node }, id: string): Node
		local r: any = { id = id, grow = 1, basis = 0, min_w = 0, h = 28, p = 2, gap = 2, rounded = 8, bg = L.field }
		for _, c in children do
			table.insert(r, c)
		end
		return ui.row(r)
	end
	local h = {}
	for _, o in { { "left", "tleft", "Align text left" }, { "center", "tcenter", "Align text centre" }, { "right", "tright", "Align text right" }, { "justify", "tjustify", "Justify text" } } do
		local on = (talign or "left") == o[1]
		table.insert(h, toggle(L, Look, "text-align-" .. o[1], o[2], o[3], on, false, function()
			ctx.update({ textAlign = if o[1] == "left" then "__null" else o[1] }, "Text align")
		end))
	end
	local v = {}
	for _, o in { { "top", "vtop", "Align text top" }, { "middle", "vmiddle", "Align text middle" }, { "bottom", "vbottom", "Align text bottom" } } do
		local on = (valign or "top") == o[1]
		table.insert(v, toggle(L, Look, "text-valign-" .. o[1], o[2], o[3], on, false, function()
			ctx.update({ textAlignVertical = if o[1] == "top" then "__null" else o[1] }, "Text vertical align")
		end))
	end
	table.insert(out, ui.row { id = "type-align", w_full = true, gap = 6, track(h, "text-align"), ui.div { w = 84, shrink = 0, track(v, "text-valign") } })

	-- Style: italic, underline, strikethrough.
	local fs, fs_mixed = ctx.prop("fontStyle")
	local un, un_mixed = ctx.prop("underline")
	local st, st_mixed = ctx.prop("strikethrough")
	local italic = fs == "italic"
	table.insert(out, ui.row {
		id = "type-style",
		w_full = true,
		gap = 6,
		track({
			toggle(L, Look, "text-italic", "italic", "Italic", italic, fs_mixed, function()
				ctx.update({ fontStyle = if italic and not fs_mixed then "__null" else "italic" }, "Italic")
			end),
			toggle(L, Look, "text-underline", "underline", "Underline", un == true, un_mixed, function()
				ctx.update({ underline = if un == true and not un_mixed then "__null" else true }, "Underline")
			end),
			toggle(L, Look, "text-strike", "strike", "Strikethrough", st == true, st_mixed, function()
				ctx.update({ strikethrough = if st == true and not st_mixed then "__null" else true }, "Strikethrough")
			end),
		}, "text-decoration"),
	})

	-- Link.
	local href, href_mixed = ctx.prop("href")
	table.insert(out, Kit.field(L, {
		id = "text-link",
		tip = "Link",
		mono = false,
		leading = ctx.lead_icon("link"),
		value = function(): string?
			if href_mixed then
				return nil
			end
			return if type(href) == "string" then href else ""
		end,
		placeholder = "Link",
		commit = function(t: string)
			t = string.gsub(string.gsub(t, "^%s+", ""), "%s+$", "")
			if t == (href or "") then
				return
			end
			if t == "" then
				ctx.update({ href = "__null" }, "Remove link")
			elseif M.safe_link(t) then
				ctx.update({ href = t }, "Link")
			elseif M.safe_link("https://" .. t) and string.find(t, "%.") then
				ctx.update({ href = "https://" .. t }, "Link")
			elseif ctx.toast then
				ctx.toast("Link not set", "Use an https, mailto or tel address, or #frame", "danger")
			end
		end,
	}))

	-- The family: variable axes, named styles, source and missing font.
	local fam, fam_mixed = ctx.prop("fontFamily")
	local family = if fam_mixed then nil else ctx.resolve(fam or "Geist")
	if type(family) == "string" then
		-- A missing family: the warning and Replace (a binding, so it shows as
		-- soon as `type_fonts` answers; the picker is built when it opens).
		local open = M.replace_open
		if open:peek() then
			open:set(false)
		end
		local replace_btn = ui.button {
			id = "type-replace",
			label = "Replace font",
			w = 104,
			h = 28,
			pl = 8,
			pr = 8,
			gap = 6,
			rounded = 8,
			border = 0,
			bg = L.field,
			hover = { bg = L.field_active },
			focus = { outline = 1, outline_color = L.accent },
			items = "center",
			on_click = function()
				M.refresh(ctx.source and ctx.source.did, true)
				open:set(not open:peek())
			end,
			ui.text { "Replace", text_size = 12, color = L.fg, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
			ui.div { shrink = 0, color = L.faint, Kit.icon("chevDown", 13) },
		}
		table.insert(out, ui.show(function(): boolean
			M.info:get()
			return M.is_missing(family)
		end, ui.row {
			id = "type-missing",
			w_full = true,
			gap = 6,
			items = "center",
			ui.div { shrink = 0, color = L.warn or L.danger or L.accent_fg, Kit.icon("alert", 14) },
			ui.text { "Font not found", text_size = 12, color = L.fg, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
			ui.popover {
				open = open,
				autofocus = true,
				focus_home = true,
				label = "Replace font",
				-- (opens beside the island, as the font field's picker: the
				-- button sits at the row's right end)
				placement = { side = "left", align = "start", offset = 18 + ((Look.RIGHT_W or 272) - 26 - 104) },
				anchor = replace_btn,
				w = 240,
				p = 0,
				rounded = 12,
				bg = L.pop,
				border = 1,
				border_color = L.border,
				shadow = L.pop_shadow,
				build = function(): Node
					return M.Picker {
						L = L,
						Kit = Kit,
						Look = Look,
						value = family,
						close = function()
							open:set(false)
						end,
						pick = function(name: string)
							open:set(false)
							local did = ctx.source and ctx.source.did
							zeron.service():call("type_font_replace", { did = did, from = family, to = name }):after(function(res: any)
								M.set_info(res)
								M.focus_family()
								if ctx.toast then
									ctx.toast(`Replaced {family} with {name}`, `{res.replaced or 0} layers`)
								end
							end, function(e: any)
								if ctx.toast then
									ctx.toast("Could not replace the font", tostring(e), "danger")
								end
							end)
						end,
					}
				end,
			},
		}))
		table.insert(out, live(function(): Node
			local f = M.family_info(family)
			local col: any = { id = "type-family-detail", w_full = true, gap = 8 }
			if f and f.axes and #f.axes > 0 and #sel >= 1 then
				local n1 = sel[1].node
				table.insert(col, ctx.sub("Variable axes"))
				if f.instances and #f.instances > 0 then
					local items = {}
					for _, inst in f.instances do
						table.insert(items, {
							label = inst.name,
							on_click = function()
								ctx.update(function(s: any): { [string]: any }
									local p: any = {}
									local fv = {}
									for tag, val in inst.coords or {} do
										if tag == "wght" then
											p.fontWeight = math.floor(val + 0.5)
										elseif tag == "ital" then
											p.fontStyle = if val >= 0.5 then "italic" else "__null"
										elseif tag ~= "opsz" then
											fv[tag] = val
										end
									end
									p.fontVariations = if next(fv) then fv else "__null"
									return p
								end, "Named style")
							end,
						})
					end
					table.insert(col, ctx.dropdown({ id = "type-instance", label = "Named style", value = function(): string
						return "Named style"
					end, items = items, menu_w = 200 }))
				end
				for _, a in f.axes do
					local lo, hi = math.min(a.start, a["end"]), math.max(a.start, a["end"])
					local label = AXIS_NAMES[a.tag] or a.name or a.tag
					table.insert(col, ui.row {
						id = "type-axis-" .. a.tag,
						w_full = true,
						gap = 6,
						items = "center",
						ui.text { label, text_size = 12, color = L.muted, font = Look.UI, w = 92, shrink = 0, truncate = true },
						ui.div {
							grow = 1,
							min_w = 0,
							Kit.num(L, {
								id = "type-axis-num-" .. a.tag,
								tip = `{label} {lo}–{hi}`,
								get = function(): number?
									return M.axis_value(n1, a)
								end,
								set = function(x: number)
									x = math.clamp(x, lo, hi)
									ctx.update(function(s: any): { [string]: any }
										return M.axis_props(s.node, a.tag, x)
									end, label)
								end,
								min = lo,
								max = hi,
								step = if hi - lo <= 2 then 0.1 else 1,
								trailing = if M.PREVIEWED[a.tag] then nil else ui.div { shrink = 0, pr = 6, color = L.faint, tooltip = Kit.tip(L, "Kept and exported; the canvas previews weight, optical size, italic and slant"), M.icon("variable", 12) },
							}),
						},
					})
				end
				local fv = n1.fontVariations
				if type(fv) == "table" and next(fv) ~= nil then
					table.insert(col, ui.button {
						id = "type-axes-reset",
						label = "Reset axes",
						w_full = true,
						h = 28,
						rounded = 8,
						border = 0,
						bg = L.field,
						hover = { bg = L.field_active },
						items = "center",
						justify = "center",
						on_click = function()
							ctx.update({ fontVariations = "__null" }, "Reset axes")
						end,
						ui.text { "Reset axes", text_size = 12, weight = 500, color = L.fg, font = Look.UI },
					})
				end
			end
			if f then
				table.insert(col, ui.row {
					id = "type-source",
					w_full = true,
					gap = 6,
					items = "center",
					tooltip = if f.license or f.license_url then Kit.tip(L, (f.license or "") .. (if f.license_url then "\n" .. f.license_url else "")) else nil,
					ui.text { f.label or "", text_size = 12, color = L.faint, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
					if f.license then ui.text { "Licence", text_size = 12, color = L.faint, font = Look.UI, shrink = 0 } else ui.div {},
				})
			end
			return ui.column(col)
		end))
	end
	return out
end

return M
