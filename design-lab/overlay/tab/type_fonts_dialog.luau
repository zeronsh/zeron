--!nonstrict
-- Lane 09 Typography: the Custom fonts dialog (audit 067), as version 2.0.2's:
-- the document's families on the left, the chosen family's styles on the
-- right (each with its weight, file, axes, licence and embedding), Import
-- fonts and dropped files, rename a family, remove a family or a style,
-- locate a missing file, then Save: one undo step ("Custom fonts").
-- Changes stay in the dialog until Save; Cancel or Escape drops them.
local ui = require("./pointer").ui
local zeron = require("../zeron")("design-lab")
local Panel = require("./type_panel")

local M = {}

M.FILTERS = { { "Fonts", { "ttf", "otf", "ttc", "otc", "woff", "woff2" } } }

local WEIGHTS = { [100] = "Thin", [200] = "Extra Light", [300] = "Light", [400] = "Regular", [500] = "Medium", [600] = "Semi Bold", [700] = "Bold", [800] = "Extra Bold", [900] = "Black", [950] = "Heavy" }

-- A style's name: "Bold Italic", "Variable", "Variable Italic".
function M.style_name(st: any): string
	local variable = false
	for _, a in (if type(st.axes) == "table" then st.axes else {}) do
		if a.tag == "wght" then
			variable = true
		end
	end
	if variable then
		return if st.italic then "Variable Italic" else "Variable"
	end
	local w = st.weight or 400
	local snapped = math.clamp(math.floor(w / 100 + 0.5) * 100, 100, 900)
	local base = WEIGHTS[w] or WEIGHTS[snapped] or tostring(w)
	if st.italic then
		return if base == "Regular" then "Italic" else base .. " Italic"
	end
	return base
end

-- The style's detail line: file and axis ranges.
function M.style_detail(st: any): string
	local parts = {}
	local where = st.file or st.url or ""
	if string.sub(where, 1, 5) == "font:" then
		where = "Stored in this document"
	end
	table.insert(parts, where)
	for _, a in (if type(st.axes) == "table" then st.axes else {}) do
		table.insert(parts, `{Panel.AXIS_NAMES[a.tag] or a.tag} {math.floor(a.start * 100 + 0.5) / 100}–{math.floor(a["end"] * 100 + 0.5) / 100}`)
	end
	return table.concat(parts, "   ")
end

-- Staged entries from doc.fonts (`type_fonts`'s `document`).
function M.entries_of(document: any): { any }
	local out, id = {}, 0
	for _, fam in (if type(document) == "table" then document else {}) do
		for _, st in fam.styles or {} do
			id += 1
			table.insert(out, { id = id, status = if st.status == "missing" then "missing" else "ready", family = fam.name, style = st })
		end
	end
	return out
end

-- doc.fonts from staged entries (ready and missing styles; errors dropped).
function M.fonts_of(entries: { any }): { any }
	local out, by = {}, {}
	for _, e in entries do
		if e.status == "ready" or e.status == "missing" then
			local f = by[e.family]
			if not f then
				f = { name = e.family, styles = {} }
				by[e.family] = f
				table.insert(out, f)
			end
			local st = table.clone(e.style)
			st.status = nil
			table.insert(f.styles, st)
		end
	end
	return out
end

-- Adds import results to `entries` (by url, once), replacing pending `ids`.
function M.merge(entries: { any }, pending: { number }, result: any, next_id: () -> number): ({ any }, string?)
	local drop = {}
	for _, id in pending do
		drop[id] = true
	end
	local have = {}
	local function sig(st: any): string
		return tostring(st.url) .. "|" .. tostring(st.weight) .. tostring(st.italic)
	end
	for _, e in entries do
		if e.status == "ready" or e.status == "missing" then
			have[sig(e.style)] = true
		end
	end
	local out = {}
	for _, e in entries do
		if not drop[e.id] then
			table.insert(out, e)
		end
	end
	local first = nil
	for _, r in (result and result.entries) or {} do
		if not have[sig(r.style)] then
			have[sig(r.style)] = true
			table.insert(out, { id = next_id(), status = "ready", family = r.family, style = r.style })
			first = first or r.family
		end
	end
	for _, er in (result and result.errors) or {} do
		table.insert(out, { id = next_id(), status = "error", label = er.name, message = er.message })
	end
	return out, first
end

function M.Dialog(props: any): Node
	local L, Kit, Look = props.L, props.Kit, props.Look
	local did = props.did
	local entries = ui.use_state(M.entries_of((Panel.info:peek() or {}).document))
	local chosen = ui.use_state("")
	local busy = ui.use_state(0)
	local over = ui.use_state(false)
	local counter = 1000
	local function next_id(): number
		counter += 1
		return counter
	end
	local function toast(title: string, body: string?, tone: string?)
		if props.toast then
			props.toast(title, body, tone)
		end
	end

	-- Reads `files` one at a time and imports each.
	local function import(files: { any })
		local list = entries:peek()
		local queue = {}
		for _, f in files do
			local id = next_id()
			table.insert(list, { id = id, status = "pending", label = if type(f) == "table" then f.name or "font" else tostring(f) })
			table.insert(queue, { file = f, id = id })
		end
		entries:set(table.clone(list))
		busy:set(busy:peek() + #queue)
		local function step(i: number)
			local q = queue[i]
			if not q then
				return
			end
			local function done(result: any)
				local merged, first = M.merge(entries:peek(), { q.id }, result, next_id)
				entries:set(merged)
				if first and chosen:peek() == "" then
					chosen:set(first)
				end
				busy:set(math.max(0, busy:peek() - 1))
				step(i + 1)
			end
			local name = if type(q.file) == "table" then q.file.name or "font" else "font"
			local ok, pending = pcall(ui.read_file, q.file, { base64 = true })
			if not ok then
				done({ entries = {}, errors = { { name = name, message = "Could not read the file. Use Import fonts to choose it." } } })
				return
			end
			pending:after(function(b64: string)
				if type(b64) ~= "string" or b64 == "" then
					done({ entries = {}, errors = { { name = name, message = "Could not read the file" } } })
					return
				end
				zeron.service():call("type_font_import", { files = { { name = name, base64 = b64 } } }, { timeout = 120 }):after(done, function(e: any)
					done({ entries = {}, errors = { { name = name, message = "Failed to import font file: " .. tostring(e) } } })
				end)
			end, function()
				done({ entries = {}, errors = { { name = name, message = "Could not read the file. Use Import fonts to choose it." } } })
			end)
		end
		step(1)
	end
	local function pick_files()
		ui.open_files({ title = "Import fonts", multiple = true, filters = M.FILTERS } :: any):after(function(files: any)
			if type(files) == "table" and #files > 0 then
				import(files)
			end
		end, function(e: any)
			toast("Could not open files", tostring(e), "danger")
		end)
	end
	local function locate(e: any)
		ui.open_files({ title = `Locate {e.family}`, filters = M.FILTERS } :: any):after(function(files: any)
			local f = files and files[1]
			if not f then
				return
			end
			ui.read_file(f, { base64 = true }):after(function(b64: string)
				zeron.service():call("type_font_locate", { did = did, url = e.style.url, name = f.name, base64 = b64 }, { timeout = 120 }):after(function(r: any)
					Panel.set_info(r)
					-- Keep staged edits; take the located style's new state.
					local list = entries:peek()
					local fresh = M.entries_of(r.document)
					for i, x in list do
						if x.status == "missing" and x.style.url == e.style.url then
							for _, y in fresh do
								if y.style.url == e.style.url and y.status == "ready" then
									list[i] = { id = x.id, status = "ready", family = x.family, style = y.style }
								end
							end
						end
					end
					entries:set(table.clone(list))
				end, function(err: any)
					toast("Could not use that file", tostring(err), "danger")
				end)
			end, function(err: any)
				toast("Could not read the file", tostring(err), "danger")
			end)
		end)
	end
	local function save()
		local fonts = M.fonts_of(entries:peek())
		zeron.service():call("type_fonts_save", { did = did, fonts = fonts }, { timeout = 120 }):after(function(r: any)
			Panel.set_info(r)
			props.close()
			if r.warnings and r.warnings[1] then
				toast("Custom fonts saved", r.warnings[1])
			end
		end, function(e: any)
			toast("Could not save custom fonts", tostring(e), "danger")
		end)
	end
	local function rename(old: string, new: string)
		new = string.gsub(string.gsub(new, "^%s+", ""), "%s+$", "")
		if new == "" or new == old then
			return
		end
		local list = {}
		for _, e in entries:peek() do
			if e.family == old then
				local c = table.clone(e)
				c.family = new
				table.insert(list, c)
			else
				table.insert(list, e)
			end
		end
		entries:set(list)
		chosen:set(new)
	end
	local function remove(pred: (e: any) -> boolean)
		local list = {}
		for _, e in entries:peek() do
			if not pred(e) then
				table.insert(list, e)
			end
		end
		entries:set(list)
	end

	local function small_btn(id: string, icon: string, label: string, fn: () -> ()): Node
		return Kit.icon_btn(L, { id = id, icon = icon, label = label, on_click = fn, size = 24, icon_size = 13 })
	end

	local function families(): ({ any }, { any })
		local fams, by, others = {}, {}, {}
		for _, e in entries:get() do
			if e.status == "ready" or e.status == "missing" then
				local f = by[e.family]
				if not f then
					f = { name = e.family, entries = {} }
					by[e.family] = f
					table.insert(fams, f)
				end
				table.insert(f.entries, e)
			else
				table.insert(others, e)
			end
		end
		for _, f in fams do
			table.sort(f.entries, function(a, b)
				local wa, wb = a.style.weight or 400, b.style.weight or 400
				if wa ~= wb then
					return wa < wb
				end
				return (if a.style.italic then 1 else 0) < (if b.style.italic then 1 else 0)
			end)
		end
		return fams, others
	end

	local body = ui.component(function(): Node
		local fams, others = families()
		if #fams == 0 and #others == 0 then
			return ui.column {
				id = "type-fonts-empty",
				grow = 1,
				w_full = true,
				p = 16,
				ui.column {
					grow = 1,
					w_full = true,
					gap = 6,
					items = "center",
					justify = "center",
					rounded = 12,
					border = 2,
					border_color = if over:get() then L.accent else L.border,
					bg = if over:get() then L.accent_soft else "#00000000",
					ui.div { color = L.faint, Panel.icon("upload", 22) },
					ui.text { "Drop font files here", text_size = 13, weight = 500, color = L.fg, font = Look.UI },
					ui.text { "TTF, OTF, TTC or WOFF", text_size = 12, color = L.faint, font = Look.UI },
				},
			}
		end
		local sel = nil
		for _, f in fams do
			if f.name == chosen:get() then
				sel = f
			end
		end
		sel = sel or fams[1]
		local left: any = { id = "type-fonts-families", w = 176, shrink = 0, h_full = true, p = 8, gap = 2, border_sides = { 0, 1, 0, 0 }, border_color = L.border }
		for _, f in fams do
			local on = sel == f
			local missing = false
			for _, e in f.entries do
				missing = missing or e.status == "missing"
			end
			table.insert(left, ui.row {
				id = "type-fonts-family-" .. string.gsub(string.lower(f.name), "[^%w]+", "-"),
				w_full = true,
				h = 32,
				pl = 8,
				pr = 2,
				gap = 4,
				rounded = 8,
				items = "center",
				bg = if on then L.field_active else "#00000000",
				hover = { bg = L.hover },
				on_click = function()
					chosen:set(f.name)
				end,
				cursor = "pointer",
				ui.text { f.name, text_size = 12, color = L.fg, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
				if missing then ui.div { shrink = 0, color = L.warn or L.danger or L.accent_fg, Kit.icon("alert", 12) } else ui.div {},
				small_btn("type-fonts-remove-family-" .. string.gsub(string.lower(f.name), "[^%w]+", "-"), "trash", `Remove {f.name}`, function()
					remove(function(e)
						return (e.status == "ready" or e.status == "missing") and e.family == f.name
					end)
				end),
			})
		end
		for _, e in others do
			table.insert(left, ui.row {
				w_full = true,
				h = 32,
				pl = 8,
				pr = 2,
				gap = 4,
				rounded = 8,
				items = "center",
				tooltip = if e.message then Kit.tip(L, e.message) else nil,
				ui.div { shrink = 0, color = if e.status == "error" then (L.danger or L.accent_fg) else L.faint, Kit.icon(if e.status == "error" then "alert" else "loader", 12) },
				ui.text { e.label or "", text_size = 12, color = if e.status == "error" then L.muted else L.faint, font = Look.UI, grow = 1, truncate = true, min_w = 0 },
				if e.status == "error" then small_btn("type-fonts-dismiss-" .. e.id, "x", "Dismiss", function()
					remove(function(x)
						return x.id == e.id
					end)
				end) else ui.div {},
			})
		end
		local right: any = { id = "type-fonts-detail", grow = 1, min_w = 0, h_full = true, p = 16, gap = 8 }
		if sel then
			table.insert(right, Kit.field(L, {
				id = "type-fonts-name",
				tip = "Family name",
				mono = false,
				value = function(): string?
					return sel.name
				end,
				commit = function(t: string)
					rename(sel.name, t)
				end,
			}))
			for _, e in sel.entries do
				local st = e.style
				local tip = M.style_detail(st)
				if st.license or st.embedding then
					tip ..= "\n" .. (st.embedding or "") .. (if st.license then "\n" .. st.license else "")
				end
				table.insert(right, ui.row {
					id = "type-fonts-style-" .. e.id,
					w_full = true,
					min_h = 40,
					gap = 8,
					items = "center",
					tooltip = Kit.tip(L, tip),
					ui.column {
						grow = 1,
						min_w = 0,
						gap = 2,
						ui.text { M.style_name(st), text_size = 13, color = L.fg, font = Look.UI, truncate = true, w_full = true },
						ui.text { if e.status == "missing" then "Missing file: " .. tostring(st.url) else M.style_detail(st), text_size = 12, color = if e.status == "missing" then (L.warn or L.danger or L.muted) else L.faint, font = Look.UI, truncate = true, w_full = true },
					},
					if st.bundle == false or st.project == false then ui.div { shrink = 0, color = L.faint, tooltip = Kit.tip(L, if st.project == false then (st.embedding or "Restricted licence") else "Not bundled: this document opts out"), Kit.icon("lock", 13) } else ui.div {},
					if e.status == "missing" then Kit.button(L, { id = "type-fonts-locate-" .. e.id, label = "Locate", h = 28, on_click = function()
						locate(e)
					end }) else ui.div {},
					small_btn("type-fonts-remove-style-" .. e.id, "trash", "Remove style", function()
						remove(function(x)
							return x.id == e.id
						end)
					end),
				})
			end
		end
		return ui.row {
			id = "type-fonts-body",
			grow = 1,
			w_full = true,
			min_h = 0,
			ui.scroll(left),
			ui.scroll(right),
		}
	end)({})

	return ui.column {
		id = "type-fonts-dialog",
		w = 560,
		h = 460,
		bg = L.panel_solid,
		rounded = 12,
		on_file_hover = function(on: boolean)
			over:set(on)
		end,
		on_file_drop = function(files: any)
			over:set(false)
			if type(files) == "table" and #files > 0 then
				import(files)
			end
		end,
		on_key = function(k: any): boolean?
			if k.key == "Escape" then
				props.close()
				return true
			end
			return nil
		end,
		ui.column {
			w_full = true,
			px = 20,
			py = 16,
			gap = 2,
			border_sides = { 0, 0, 1, 0 },
			border_color = L.border,
			ui.text { "Custom fonts", text_size = 14, weight = 600, color = L.fg, font = Look.UI },
			ui.text { "Available in this document only", text_size = 12, color = L.faint, font = Look.UI },
		},
		body,
		ui.row {
			w_full = true,
			px = 20,
			py = 12,
			gap = 8,
			items = "center",
			border_sides = { 1, 0, 0, 0 },
			border_color = L.border,
			Kit.button(L, { id = "type-fonts-import", label = "Import fonts", icon = "plus", h = 32, on_click = pick_files }),
			ui.div { grow = 1 },
			Kit.button(L, { id = "type-fonts-cancel", label = "Cancel", h = 32, kind = "ghost", on_click = props.close }),
			ui.component(function(): Node
				return Kit.button(L, { id = "type-fonts-save", label = if busy:get() > 0 then "Importing…" else "Save", kind = "primary", h = 32, disabled = busy:get() > 0, on_click = save })
			end)({}),
		},
	}
end

-- The dialog's mount point: a zero-size anchor (the parity inspector hook)
-- holding the dialog's popover while `Panel.dialog` is set.
function M.mount(ctx: any): Node
	local source = ctx.source
	return ui.component(function(): Node
		local open = ui.use_state(false)
		ui.effect(function()
			local want = Panel.dialog:get()
			if want and source and source.did then
				-- Fresh document fonts before the dialog reads them.
				zeron.service():call("type_fonts", { did = source.did }):after(function(r: any)
					Panel.set_info(r)
					open:set(true)
				end, function(e: any)
					Panel.dialog:set(false)
					if ctx.toast then
						ctx.toast("Could not read this document's fonts", tostring(e), "danger")
					end
				end)
			else
				open:set(false)
			end
		end)
		ui.effect(function()
			if not open:get() and Panel.dialog:peek() then
				ui.after(0, function()
					if not open:peek() then
						Panel.dialog:set(false)
					end
				end)
			end
		end)
		return ui.popover {
			open = open,
			autofocus = true,
			focus_home = true,
			label = "Custom fonts",
			placement = { side = "left", align = "end", offset = 18 },
			anchor = ui.div { id = "type-fonts-anchor", w = 1, h = 1 },
			w = 560,
			p = 0,
			rounded = 12,
			bg = ctx.L.pop,
			border = 1,
			border_color = ctx.L.border,
			shadow = ctx.L.pop_shadow,
			build = function(): Node
				return M.Dialog {
					L = ctx.L,
					Kit = ctx.Kit,
					Look = ctx.Look,
					did = source.did,
					toast = ctx.toast,
					close = function()
						open:set(false)
						Panel.dialog:set(false)
					end,
				}
			end,
		}
	end)({})
end

return M
