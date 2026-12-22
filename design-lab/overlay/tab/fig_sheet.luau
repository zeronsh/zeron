--!nocheck
-- Lane 21: the Figma sheet over the editor. Two modes:
--   pages  : choose pages (each, or all), destination (new design, new pages,
--            this page), then import
--   report : what the import changed or left out, component links the file
--            doesn't contain, missing pictures and fonts
-- One request at a time, shown by the editor of that design.
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local M = {}

local request = ui.state("lab.figma.sheet", false :: any)
local serial = 0

function M.open(r: any)
	serial += 1
	r.key = `fig{serial}`
	request:set(r)
end

function M.close()
	local r = request:peek()
	if r and r.mode == "pages" and r.scan and r.scan.ticket and not r.done then
		require("./fig_sdk").call("fig_cancel", { ticket = r.scan.ticket }, nil, nil, nil)
	end
	request:set(false)
end

function M.current(): any
	return request:peek()
end

local function head(L, title: string, onClose)
	return ui.row {
		w_full = true,
		pt = 14,
		pr = 12,
		pl = 18,
		gap = 6,
		items = "center",
		ui.text { title, text_size = 15, weight = 600, color = L.fg, font = Look.UI, grow = 1, min_w = 0, truncate = true },
		Kit.icon_btn(L, { id = "figma-sheet-close", icon = "x", label = "Close", size = 24, icon_size = 15, color = L.faint, on_click = onClose }),
	}
end

local function line(L, text: string, muted: boolean?)
	return ui.text { text, text_size = if muted then 12 else 13, color = if muted then L.muted else L.fg, font = Look.UI, w_full = true, wrap = true }
end

local function pagesBody(L, props, r)
	return ui.component(function()
		local scan = r.scan
		local pages = scan.pages or {}
		local chosen = ui.use_state((function()
			local t = {}
			for i = 1, #pages do
				t[i] = true
			end
			return t
		end)())
		local dest = ui.use_state(if props.source.did then "pages" else "new")
		local busy = ui.use_state(false)
		local function count(): number
			local n = 0
			for i = 1, #pages do
				if chosen:get()[i] then
					n += 1
				end
			end
			return n
		end
		local list: any = { id = "figma-pages", w_full = true, gap = 2, max_h = 260, overflow_y = "auto", px = 18 }
		table.insert(list, ui.row {
			w_full = true,
			h = 32,
			items = "center",
			Kit.check(L, {
				id = "figma-page-all",
				label = "All pages",
				get = function(): boolean
					return count() == #pages
				end,
				set = function(on: boolean)
					local t = {}
					for i = 1, #pages do
						t[i] = on
					end
					chosen:set(t)
				end,
			}),
		})
		table.insert(list, ui.div { w_full = true, h = 1, bg = L.border })
		for i, p in pages do
			table.insert(list, ui.row {
				w_full = true,
				h = 30,
				gap = 8,
				items = "center",
				ui.div {
					grow = 1,
					min_w = 0,
					Kit.check(L, {
						id = `figma-page-{i}`,
						label = p.name,
						get = function(): boolean
							return chosen:get()[i] == true
						end,
						set = function(on: boolean)
							local t = table.clone(chosen:peek())
							t[i] = on
							chosen:set(t)
						end,
					}),
				},
				ui.text { `{p.layers} {if p.layers == 1 then "layer" else "layers"}`, text_size = 12, color = L.muted, font = Look.UI, shrink = 0 },
			})
		end
		local options = { { value = "new", label = "New design" } }
		if props.source.did then
			table.insert(options, { value = "pages", label = "New pages" })
			table.insert(options, { value = "page", label = "This page" })
		end
		return ui.column {
			w_full = true,
			gap = 12,
			pb = 16,
			ui.div { px = 18, w_full = true, line(L, `{scan.name or "Figma file"}: {#pages} {if #pages == 1 then "page" else "pages"}{if (scan.images or 0) > 0 then `, {scan.images} pictures` else ""}`, true) },
			ui.column(list),
			ui.column {
				w_full = true,
				px = 18,
				gap = 6,
				ui.text { "Import into", text_size = 12, weight = 600, color = L.fg, font = Look.UI },
				Kit.seg(L, {
					value = function()
						return dest:get()
					end,
					options = options,
					commit = function(v)
						dest:set(v)
					end,
				}),
			},
			ui.row {
				w_full = true,
				px = 18,
				gap = 8,
				justify = "end",
				Kit.button(L, { id = "figma-cancel", label = "Cancel", on_click = M.close }),
				ui.presence(function(): string
					return `{count()}:{busy:get()}`
				end, function(): any
					local n = count()
					return Kit.button(L, {
						id = "figma-import",
						label = if busy:peek() then "Importing" elseif n == 0 then "Import" else `Import {n} {if n == 1 then "page" else "pages"}`,
						kind = "primary",
						disabled = n == 0 or busy:peek(),
						on_click = function()
							local list2 = {}
							for k = 1, #pages do
								if chosen:peek()[k] then
									table.insert(list2, pages[k].index)
								end
							end
							if #list2 == 0 or busy:peek() then
								return
							end
							busy:set(true)
							require("./fig_flow").import(props.source, scan, list2, dest:peek(), props.toast, function(res)
								busy:set(false)
								if not res then
									return
								end
								r.done = true
								local rep = res.report
								if dest:peek() ~= "new" and rep and (#rep.notes > 0 or #rep.unresolved > 0) then
									M.open({ did = props.source.did, mode = "report", report = rep, summary = res.summary })
								else
									request:set(false)
								end
							end)
						end,
					})
				end),
			},
		}
	end)({})
end

local function reportBody(L, r)
	local rep = r.report or {}
	local rows: any = { id = "figma-report", w_full = true, gap = 6, px = 18, pb = 16, max_h = 360, overflow_y = "auto" }
	local summary = r.summary or rep.summary or {}
	if summary[1] then
		table.insert(rows, line(L, summary[1]))
	end
	for i = 2, #summary do
		table.insert(rows, line(L, summary[i], true))
	end
	local unresolved = rep.unresolved or {}
	if #unresolved > 0 then
		table.insert(rows, ui.text { "Component links not in this file", text_size = 12, weight = 600, color = L.fg, font = Look.UI, pt = 6 })
		for i, u in unresolved do
			if i > 30 then
				table.insert(rows, line(L, `{#unresolved - 30} more`, true))
				break
			end
			table.insert(rows, ui.row {
				w_full = true,
				gap = 8,
				items = "center",
				ui.text { u.name or u.id or "Instance", text_size = 13, color = L.fg, font = Look.UI, grow = 1, min_w = 0, truncate = true },
				ui.text { `Component {u.component or "unknown"}`, text_size = 12, color = L.muted, font = Look.UI, shrink = 0 },
			})
		end
	end
	local fonts = rep.fonts or {}
	if #fonts > 0 then
		table.insert(rows, ui.text { "Fonts", text_size = 12, weight = 600, color = L.fg, font = Look.UI, pt = 6 })
		local chips: any = { w_full = true, gap = 4, wrap = true }
		for _, f in fonts do
			table.insert(chips, ui.div { px = 8, py = 3, rounded = 6, bg = L.field, ui.text { f, text_size = 12, color = L.fg, font = Look.UI } })
		end
		table.insert(rows, ui.row(chips))
	end
	table.insert(rows, ui.row {
		w_full = true,
		justify = "end",
		pt = 6,
		Kit.button(L, { id = "figma-report-done", label = "Done", kind = "primary", on_click = M.close }),
	})
	return ui.column(rows)
end

-- props = { L, source, left = () -> number, toast }
function M.Sheet(props)
	local L = props.L
	return ui.presence(function(): string
		local r = request:get()
		if r and r.did == props.source.did then
			return r.key
		end
		return "none"
	end, function(key: string): any
		if key == "none" then
			return ui.div { absolute = true, w = 0, h = 0, pointer_events = "none" }
		end
		local r = request:peek()
		local title = if r.mode == "report" then "Figma import" else "Import from Figma"
		return ui.column {
			id = "figma-sheet",
			role = "dialog",
			label = title,
			absolute = true,
			left = props.left,
			top = 80,
			w = 440,
			rounded = 14,
			bg = L.panel_solid,
			border = 1,
			border_color = L.border,
			shadow = L.pop_shadow,
			overflow = "hidden",
			gap = 10,
			on_key = function(k: any): boolean?
				if k.key == "Escape" then
					M.close()
					return true
				end
				return nil
			end,
			head(L, title, M.close),
			if r.mode == "report" then reportBody(L, r) else pagesBody(L, props, r),
		}
	end)
end

return M
