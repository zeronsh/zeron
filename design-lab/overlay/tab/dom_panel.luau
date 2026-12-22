--!nonstrict
-- The browser's Inspect panel (lane 20), mounted under the live page by the
-- browser sidebar (tab/browser.luau):
--   require("./dom_panel").view({ web, url, did, L?, dark? })
--
-- Inspect and Measure pick elements in the page (Esc ends, arrows walk the
-- tree, Alt measures). The selected element's box model, type, paint, layout
-- and copyable CSS show here. Add puts the element, the visible area or the
-- whole page on the board as editable layers that remember their element; a
-- Picture puts a screenshot with its URL and viewport. Compare checks the
-- imported layers against the page now; Overlay lays the Design over it.
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local Session = require("./dom_session")
local Drop = require("./dom_drop")
local zeron = require("../zeron")("design-lab")

local M = {}

local CLEAR = "#00000000"

local function round(v: any): string
	if type(v) ~= "number" then
		return "0"
	end
	local r = math.floor(v * 10 + 0.5) / 10
	if r == math.floor(r) then
		return tostring(math.floor(r))
	end
	return tostring(r)
end

local host_key = Session.key_of

-- A key line: label, value (mono, truncated), optional copy.
local function line(L: any, label: string, value: string, copy: boolean?): Node
	local row: any = {
		w_full = true, h = 22, gap = 8, items = "center",
		Kit.text(L, label, { size = 12, color = L.muted }),
		ui.div { grow = 1, min_w = 0, Kit.text(L, value, { size = 12, mono = true, truncate = true }) },
	}
	if copy then
		table.insert(row, Kit.icon_btn(L, { icon = "copy", label = "Copy " .. string.lower(label), size = 22, icon_size = 13, on_click = function()
			ui.clipboard.write(value)
		end }))
	end
	return ui.row(row)
end

-- DevTools' box: margin, border, padding around the content size.
local function box_model(L: any, info: any): Node
	local b = info.box or {}
	local function band(label: string, sides: any, color: string, inner: Node): Node
		sides = if type(sides) == "table" then sides else { 0, 0, 0, 0 }
		local function n(i: number): Node
			return ui.text { round(sides[i]), text_size = 11, color = L.fg, font = Look.UI }
		end
		return ui.column {
			items = "center", gap = 1, px = 6, py = 2, rounded = 4, bg = color, border = 1, border_color = L.line,
			ui.row { w_full = true, items = "center", ui.text { label, text_size = 11, color = L.muted, font = Look.UI }, ui.div { grow = 1 }, n(1), ui.div { grow = 1 } },
			ui.row { items = "center", gap = 6, n(4), inner, n(2) },
			n(3),
		}
	end
	local content = ui.div {
		px = 6, py = 3, rounded = 3, bg = L.accent_soft, border = 1, border_color = L.line,
		ui.text { `{round(b.content and b.content.width)} × {round(b.content and b.content.height)}`, text_size = 11, color = L.fg, font = Look.UI },
	}
	return ui.row {
		id = "dom-box-model", w_full = true, justify = "center", py = 4,
		band("margin", b.margin, "#E7891822", band("border", b.border, "#F5C34222", band("padding", b.padding, "#45A32722", content))),
	}
end

local function swatch(L: any, hex: any): Node
	if type(hex) ~= "string" then
		return ui.div {}
	end
	return ui.div { w = 12, h = 12, rounded = 3, bg = hex, border = 1, border_color = L.line, shrink = 0 }
end

-- `drag()` (optional) makes the element header a drag source: dropped on the
-- board, the element goes there as editable layers (tab/dom_drop).
function M.details(L: any, info: any, measure: any?, drag: (() -> any)?): Node
	local col: any = { id = "dom-details", w_full = true, gap = 2 }
	local title = info.component or info.element or info.tag or "Element"
	local size = `{round(info.box and info.box.width)} × {round(info.box and info.box.height)}`
	local head: any = {
		id = "dom-element-head", w_full = true, h = 26, gap = 6, items = "center",
		Kit.icon(if drag then "move" else (if info.component then "component" else "code"), 14, if drag then L.muted else L.accent),
		ui.div { grow = 1, min_w = 0, Kit.text(L, title, { size = 13, weight = 600, truncate = true }) },
		Kit.text(L, size, { size = 12, color = L.muted }),
	}
	if drag then
		head.cursor = "grab"
		head.on_drag = drag
		head.drag_preview = function(_p: any): Node
			return ui.row {
				gap = 6, px = 8, h = 26, items = "center", rounded = 6, bg = L.card, border = 1, border_color = L.accent,
				Kit.icon(if info.component then "component" else "code", 14, L.accent),
				Kit.text(L, title, { size = 12, weight = 600 }),
				Kit.text(L, size, { size = 12, color = L.muted }),
			}
		end
	end
	table.insert(col, ui.row(head))
	if info.component then
		table.insert(col, line(L, "Element", info.element or info.tag or ""))
	end
	table.insert(col, line(L, "Selector", info.selector or "", true))
	if measure and type(measure.relation) == "string" then
		local text = if measure.relation == "inside" or measure.relation == "contains"
			then `top {round(measure.top)}  right {round(measure.right)}  bottom {round(measure.bottom)}  left {round(measure.left)}`
			else `horizontal {round(measure.horizontal)}  vertical {round(measure.vertical)}`
		table.insert(col, ui.row { w_full = true, h = 24, gap = 6, items = "center", Kit.icon("gap", 14, "#F43F5E"), Kit.text(L, text, { size = 12, mono = true, truncate = true }) })
	end
	table.insert(col, box_model(L, info))
	local t = info.typography or {}
	table.insert(col, Kit.text(L, "Type", { size = 12, weight = 600 }))
	table.insert(col, line(L, "Font", `{t.primary or ""} {t.weight or ""} {t.size or ""}`))
	table.insert(col, line(L, "Line", `{t.lineHeight or ""}  spacing {t.letterSpacing or ""}`))
	table.insert(col, ui.row { w_full = true, h = 22, gap = 8, items = "center", Kit.text(L, "Colour", { size = 12, color = L.muted }), swatch(L, t.color), Kit.text(L, tostring(t.color or "none"), { size = 12, mono = true }) })
	table.insert(col, Kit.text(L, "Paint", { size = 12, weight = 600 }))
	local fill = info.fill or {}
	table.insert(col, ui.row { w_full = true, h = 22, gap = 8, items = "center", Kit.text(L, "Fill", { size = 12, color = L.muted }), swatch(L, fill.color), ui.div { grow = 1, min_w = 0, Kit.text(L, tostring(fill.color or (if fill.image then "image" else "none")), { size = 12, mono = true, truncate = true }) } })
	local br = info.borders or {}
	if type(br.width) == "table" and (br.width[1] or 0) + (br.width[2] or 0) + (br.width[3] or 0) + (br.width[4] or 0) > 0 then
		table.insert(col, line(L, "Border", `{round(br.width[1])} {round(br.width[2])} {round(br.width[3])} {round(br.width[4])}  {tostring(br.color and br.color[1] or "")}`))
	end
	if type(br.radius) == "table" and (br.radius[1] or 0) + (br.radius[2] or 0) + (br.radius[3] or 0) + (br.radius[4] or 0) > 0 then
		table.insert(col, line(L, "Radius", `{round(br.radius[1])} {round(br.radius[2])} {round(br.radius[3])} {round(br.radius[4])}`))
	end
	for i, sh in (if type(info.shadow) == "table" then info.shadow else {}) do
		if i > 3 then
			break
		end
		table.insert(col, line(L, "Shadow", `{round(sh.x)} {round(sh.y)} {round(sh.blur)} {round(sh.spread)} {tostring(sh.color)}{if sh.inset then " inset" else ""}`))
	end
	if type(info.opacity) == "number" and info.opacity < 1 then
		table.insert(col, line(L, "Opacity", round(info.opacity * 100) .. "%"))
	end
	local lay = info.layout or {}
	table.insert(col, Kit.text(L, "Layout", { size = 12, weight = 600 }))
	table.insert(col, line(L, "Display", `{lay.display or ""}  {lay.position or ""}`))
	if lay.display == "flex" or lay.display == "inline-flex" then
		table.insert(col, line(L, "Flex", `{lay.direction or ""} {lay.justify or ""} {lay.align or ""} gap {lay.gap or ""}`))
	elseif lay.columns then
		table.insert(col, line(L, "Grid", tostring(lay.columns)))
	end
	if type(info.classes) == "table" and #info.classes > 0 then
		table.insert(col, line(L, "Classes", table.concat(info.classes, " "), true))
	end
	if type(info.css) == "string" and info.css ~= "" then
		table.insert(col, ui.row {
			w_full = true, h = 26, items = "center",
			Kit.text(L, "CSS", { size = 12, weight = 600 }),
			ui.div { grow = 1 },
			Kit.icon_btn(L, { id = "dom-copy-css", icon = "copy", label = "Copy CSS", size = 24, icon_size = 14, on_click = function()
				ui.clipboard.write(info.css)
			end }),
		})
		table.insert(col, ui.div {
			w_full = true, px = 8, py = 6, rounded = 6, bg = L.field,
			ui.text { info.css, text_size = 11, color = L.fg, font = Look.MONO or Look.UI, w_full = true },
		})
	end
	return ui.column(col)
end

-- A comparison report's rows: each differing layer and what differs.
function M.report_view(L: any, report: any, on_pick: (string) -> ()): Node
	local col: any = { id = "dom-compare-report", w_full = true, gap = 2 }
	for _, r in (if type(report.reports) == "table" then report.reports else {}) do
		table.insert(col, ui.row {
			w_full = true, h = 24, gap = 6, items = "center",
			Kit.icon(if r.ok then "check" else "alert", 14, if r.ok then L.accent else L.danger),
			ui.div { grow = 1, min_w = 0, Kit.text(L, tostring(r.name or "Layers") .. "  " .. tostring(r.summary or ""), { size = 12, truncate = true }) },
		})
		for i, c in (if type(r.changed) == "table" then r.changed else {}) do
			if i > 40 then
				break
			end
			local parts = {}
			for _, d in c.diffs or {} do
				local function v(x: any): string
					if type(x) == "table" then
						return `{round(x.x)},{round(x.y)}`
					end
					return if type(x) == "number" then round(x) else tostring(x)
				end
				table.insert(parts, `{d.prop} {v(d.design)} to {v(d.live)}`)
			end
			table.insert(col, ui.button {
				label = "Show " .. tostring(c.selector), w_full = true, h = 28, px = 8, gap = 6, rounded = 6, border = 0, items = "center",
				bg = CLEAR, hover = { bg = L.hover }, color = L.fg, focus = { outline = 0 },
				on_click = function()
					on_pick(c.selector)
				end,
				ui.div { grow = 1, min_w = 0, Kit.text(L, tostring(c.name) .. "  " .. table.concat(parts, ", "), { size = 12, truncate = true }) },
			})
		end
		for i, m in (if type(r.missing) == "table" then r.missing else {}) do
			if i > 10 then
				break
			end
			table.insert(col, ui.row { w_full = true, h = 22, px = 8, gap = 6, items = "center", Kit.icon("eyeOff", 13, L.muted), Kit.text(L, tostring(m.name) .. " not on the page", { size = 12, color = L.muted, truncate = true }) })
		end
	end
	return ui.column(col)
end

-- A layer drawn to PNG (base64) in this window, for the overlay.
local function render_layer(did: string, top: string, id: string, done: (string?, string?) -> ())
	local Draw = require("./draw")
	zeron.service():call("scene", { did = did, roots = { top }, node = id }):after(function(reply: any)
		local root = nil
		for _, r in (reply and reply.roots) or {} do
			if r.id == top then
				root = r
			end
		end
		local first = root and root.nodes and root.nodes[1]
		local b = first and first.box
		if not b or (b.w or 0) <= 0 then
			done(nil, "The layer has nothing to draw")
			return
		end
		Draw.ensure(Draw.picture_keys(root.nodes), function()
			local ok, p = pcall(ui.render_canvas, function(c: any)
				Draw.draw_root(c, root)
			end, { width = b.w, height = b.h, scale = math.min(1, 4096 / math.max(b.w, b.h)), x = b.x, y = b.y })
			if not ok then
				done(nil, tostring(p))
				return
			end
			p:after(function(png: string)
				done(png, nil)
			end, function(err: any)
				done(nil, tostring(err))
			end)
		end)
	end, function(err: any)
		done(nil, tostring(err))
	end)
end
M._render_layer = render_layer

function M.view(props: any): Node
	local L = props.L or Look.of(props.dark)
	local web = props.web
	local did = props.did
	local key = host_key(props.url)
	local s = Session.for_web(web, key)
	Session.start_relay()
	local service = zeron.service()

	local mode = ui.use_state("off")
	local info = ui.use_state(nil :: any)
	local measure = ui.use_state(nil :: any)
	local busy = ui.use_state(nil :: string?)
	local import_mode = ui.use_state("fixed")
	local report = ui.use_state(nil :: any)
	local overlay_on = ui.use_state(false)
	local agents = ui.use_state(Session.agents[key] ~= nil)

	local function toast(title: string, body: string?, tone: string?)
		local ok = pcall(function()
			require("./toast").show({ title = title, body = body, tone = tone :: any })
		end)
		if not ok then
			zeron.toast(title .. (if body then ": " .. body else ""))
		end
	end
	local function fail(what: string)
		return function(err: any)
			busy:set(nil)
			toast(what .. " failed", tostring(err), "danger")
		end
	end

	-- picker events from the page
	if s._panel_off then
		s._panel_off()
	end
	s._panel_off = s:on_event(function(e: any)
		if e.type == "select" and type(e.items) == "table" and e.items[1] then
			info:set(e.items[1])
			measure:set(nil)
		elseif e.type == "measure" then
			measure:set(e.measure)
		elseif e.type == "stop" then
			mode:set("off")
		end
	end)

	local theme = { accent = L.accent, surface = L.card, border = L.line, text = L.fg, font = "system-ui, sans-serif" }
	local function set_mode(m: string)
		if mode:peek() == m then
			s:stop()
			mode:set("off")
			return
		end
		s:pick(m, theme, function(_r, err)
			if err then
				toast("Inspect failed", err, "danger")
				mode:set("off")
			else
				mode:set(m)
			end
		end)
	end

	local function add(scope: string)
		if not did then
			toast("Open a Design first")
			return
		end
		local sel = info:peek()
		if scope == "element" and not sel then
			toast("Select an element", "Use Inspect, then click an element in the page")
			return
		end
		busy:set(if scope == "page" then "Capturing the page" else "Capturing")
		local args: any = { fn = "capture", scope = scope, preScroll = scope == "page" }
		if scope == "element" then
			args.ref, args.selector = sel.ref, sel.selector
		end
		s:call(args, function(cap: any, err: string?)
			if err then
				fail("Capture")(err)
				return
			end
			busy:set("Adding layers")
			local okl, Live = pcall(function() return require("./browser_live") end)
			local where = Session.placement(did, okl and Live and Live.current and Live.current() or nil)
			service:call("dom_import", { did = did, capture = cap, mode = import_mode:peek(), prefer = where.prefer, beside = where.beside }, { timeout = 120 }):after(function(r: any)
				busy:set(nil)
				if r.error then
					toast("Add to board failed", r.error, "danger")
					return
				end
				toast(`Added {r.layers or 0} layers`, if r.warnings and r.warnings[1] then r.warnings[1] else nil)
			end, fail("Add to board"))
		end)
	end

	local function picture(scope: string)
		if not did then
			toast("Open a Design first")
			return
		end
		local sel = info:peek()
		local args: any = { fn = "screenshot", scope = scope }
		if scope == "element" then
			if not sel then
				toast("Select an element", "Use Inspect, then click an element in the page")
				return
			end
			args.ref, args.selector = sel.ref, sel.selector
		end
		busy:set("Taking a picture")
		s:call(args, function(shot: any, err: string?)
			if err then
				fail("Picture")(err)
				return
			end
			service:call("dom_picture", { did = did, dataUrl = shot.dataUrl, scope = shot.scope, url = shot.url, rect = shot.rect,
				selector = sel and scope == "element" and sel.selector or nil, name = if sel and scope == "element" then (sel.component or sel.element) else nil }, { timeout = 60 }):after(function(r: any)
				busy:set(nil)
				if r.error then
					toast("Picture failed", r.error, "danger")
					return
				end
				toast("Added a picture of the " .. (if scope == "element" then "element" elseif scope == "page" then "page" else "visible area"))
			end, fail("Picture"))
		end)
	end

	local function compare()
		if not did then
			toast("Open a Design first")
			return
		end
		busy:set("Comparing")
		s:call({ fn = "capture", scope = "page", images = false }, function(cap: any, err: string?)
			if err then
				fail("Compare")(err)
				return
			end
			service:call("dom_compare", { did = did, capture = cap }, { timeout = 60 }):after(function(r: any)
				busy:set(nil)
				if r.error then
					toast("Compare failed", r.error, "danger")
					return
				end
				report:set(r)
			end, fail("Compare"))
		end)
	end

	local function overlay()
		if overlay_on:peek() then
			s:call({ fn = "overlay", off = true }, function() end)
			overlay_on:set(false)
			return
		end
		if not did then
			toast("Open a Design first")
			return
		end
		busy:set("Drawing the Design")
		service:call("dom_sources", { did = did, ids = {} }):after(function(r: any)
			local pick = nil
			for _, root in (r and r.tops) or {} do
				if root.url and host_key(root.url) == key then
					pick = root
				end
			end
			if not pick then
				busy:set(nil)
				toast("Nothing to overlay", "Add this page to the board first", "danger")
				return
			end
			render_layer(did, pick.top, pick.id, function(png: string?, err: string?)
				if not png then
					fail("Overlay")(err)
					return
				end
				s:call({ fn = "overlay", dataUrl = "data:image/png;base64," .. png, selector = pick.selector, mode = "onion", opacity = 0.5 }, function(res: any, oerr: string?)
					busy:set(nil)
					if oerr then
						toast("Overlay failed", oerr, "danger")
						return
					end
					overlay_on:set(true)
				end)
			end)
		end, fail("Overlay"))
	end

	local function pick_selector(selector: string)
		s:call({ fn = "select", selector = selector }, function(r: any, err: string?)
			if not err and type(r) == "table" then
				info:set(r)
			end
		end)
	end

	local function tool(icon: string, label: string, id: string, on: () -> boolean, run: () -> ()): Node
		return Kit.icon_btn(L, { id = id, icon = icon, label = label, size = 28, icon_size = 15, on = on, on_click = run })
	end

	local toolbar = ui.row {
		id = "dom-panel-toolbar", w_full = true, h = 36, px = 8, gap = 2, items = "center",
		border_sides = { 0, 0, 1, 0 }, border_color = L.line,
		tool("target", "Inspect elements", "dom-inspect", function()
			return mode:get() == "inspect"
		end, function()
			set_mode("inspect")
		end),
		tool("gap", "Measure between elements", "dom-measure", function()
			return mode:get() == "measure"
		end, function()
			set_mode("measure")
		end),
		ui.div { w = 1, h = 18, bg = L.line, mx = 4 },
		tool("frame", "Add element to board", "dom-add-element", function() return false end, function() add("element") end),
		tool("layers", "Add visible area to board", "dom-add-viewport", function() return false end, function() add("viewport") end),
		tool("download", "Add whole page to board", "dom-add-page", function() return false end, function() add("page") end),
		tool("image", "Add picture of element", "dom-picture", function() return false end, function()
			picture(if info:peek() then "element" else "viewport")
		end),
		ui.div { w = 1, h = 18, bg = L.line, mx = 4 },
		tool("swap", "Compare with Design", "dom-compare", function() return report:get() ~= nil end, compare),
		tool("eye", "Overlay Design on page", "dom-overlay", function() return overlay_on:get() end, overlay),
		ui.div { grow = 1 },
		ui.show(function(): boolean
			return busy:get() ~= nil
		end, ui.row { gap = 4, items = "center", Kit.icon("loader", 13, L.muted), ui.text { function(): string return busy:get() or "" end, text_size = 12, color = L.muted, font = Look.UI } }),
	}

	local options = ui.row {
		id = "dom-panel-options", w_full = true, px = 8, py = 4, gap = 8, items = "center",
		ui.div { w = 150, Kit.seg(L, {
			value = function()
				return import_mode:get()
			end,
			options = { { value = "fixed", label = "Exact", tip = "Every layer where the page drew it" }, { value = "responsive", label = "Auto layout", tip = "Rows and columns that resize" } },
			commit = function(v)
				import_mode:set(v)
			end,
		}) },
		ui.div { grow = 1 },
		Kit.check(L, { id = "dom-agents", label = "Let agents control", get = function()
			-- consent ends when the browser is presented: show what holds now
			return agents:get() and Session.agents[key] ~= nil
		end, set = function(on: boolean)
			agents:set(Session.set_agents(key, on) == true)
		end }),
	}

	local body = ui.presence(function(): string
		local i = info:get()
		local m = measure:get()
		local r = report:get()
		return (if i then tostring(i.ref) else "none") .. "|" .. (if m then tostring(m.horizontal) .. tostring(m.vertical) .. tostring(m.top) else "") .. "|" .. (if r then tostring(r) else "")
	end, function(_k: string): Node
		local col: any = { w_full = true, px = 12, py = 8, gap = 8 }
		local r = report:peek()
		if r then
			table.insert(col, ui.row { w_full = true, items = "center",
				Kit.text(L, "Compare", { size = 12, weight = 600 }), ui.div { grow = 1 },
				Kit.icon_btn(L, { icon = "x", label = "Close comparison", size = 22, icon_size = 13, on_click = function()
					report:set(nil)
				end }),
			})
			table.insert(col, M.report_view(L, r, pick_selector))
		end
		local i = info:peek()
		if i then
			table.insert(col, M.details(L, i, measure:peek(), function(): any
				local okl, Live = pcall(function() return require("./browser_live") end)
				local cur = okl and Live and Live.current and Live.current() or nil
				return Drop.payload(i, cur, import_mode:peek())
			end))
		elseif not r then
			table.insert(col, Kit.empty(L, { icon = "target", title = "Inspect an element", action = Kit.button(L, { label = "Inspect", icon = "target", kind = "primary", on_click = function()
				set_mode("inspect")
			end }) }))
		end
		return ui.column(col)
	end, { w_full = true })

	return ui.column {
		id = "dom-panel", w_full = true, h_full = true, min_h = 0,
		toolbar,
		options,
		ui.scroll { id = "dom-panel-scroll", w_full = true, grow = 1, min_h = 0, body },
	}
end

return M
