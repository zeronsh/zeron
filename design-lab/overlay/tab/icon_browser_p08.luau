--!strict
-- (design-lab p08) The icon browser in the Icon section of Properties: a
-- search field, the family (Lucide or the Lab's own set), the weight, and a
-- grid of matches. A click swaps the selected icons (one undo step), and
-- keeps their size, colour and place.
--
--   IconBrowser.Browser { L, current, weight, pick = fn(full), set_weight = fn(w) }
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local Catalog = require("../engine/icon_catalog_p08")

local M = {}

M.COLUMNS = 7
M.CELL = 30
M.LIMIT = 140

local function preview_svg(full: string, weight: number?): string?
	local svg = Catalog.svg(full)
	if not svg then
		return nil
	end
	svg = string.gsub(svg, "currentColor", "#000000")
	svg = string.gsub(svg, "var%(%-%-icon%-bg,[^%)]*%)", "none")
	local k = Catalog.weight_scale(weight)
	if k ~= 1 then
		svg = string.gsub(svg, 'stroke%-width="([%d%.]+)"', function(v: string): string
			return `stroke-width="{(tonumber(v) or 2) * k}"`
		end)
	end
	return svg
end
M.preview_svg = preview_svg

local function cell(L: any, item: { name: string, label: string }, on: boolean, weight: number?, pick: (full: string) -> ()): Node
	local code = preview_svg(item.name, weight)
	return ui.button {
		id = `icon-browser-{item.name}`,
		label = `Use icon {item.label}`,
		tooltip = item.label,
		w = M.CELL,
		h = M.CELL,
		p = 0,
		border = 0,
		rounded = 6,
		shrink = 0,
		items = "center",
		justify = "center",
		bg = if on then L.accent_soft or L.hover else "#00000000",
		hover = { bg = L.hover },
		color = if on then L.accent_fg or L.accent else L.fg_strong or L.fg,
		on_click = function()
			pick(item.name)
		end,
		if code then ui.svg { code = code, w = 18, h = 18, tint = "currentColor", label = "" } else Kit.icon("icon", 16),
	}
end

export type BrowserProps = {
	L: any,
	current: string?, -- the selection's icon (nil: mixed)
	weight: number?,
	pick: (full: string) -> (),
	set_weight: (w: number?) -> (),
}

function M.Browser(props: BrowserProps): Node
	return ui.component(function(): Node
		local L = props.L
		local cur = props.current
		local cur_set = if cur then Catalog.split(cur) else nil
		local query = ui.use_state("")
		local family = ui.use_state(if cur_set == "zeron" then "zeron" else "lucide")
		-- The grid is its own component: typing rebuilds it, not the search
		-- field (which would lose focus on every key).
		local grid = ui.component(function(): Node
			local list = Catalog.search(query:get(), family:get(), M.LIMIT)
			if #list == 0 then
				return ui.div {
					id = "icon-browser-grid",
					w_full = true,
					h = 64,
					items = "center",
					justify = "center",
					Kit.text(L, "No icons match", { size = 12, color = L.pre }),
				}
			end
			local col: any = { w_full = true, gap = 2 }
			local row: any = nil
			for k, item in list do
				if (k - 1) % M.COLUMNS == 0 then
					row = { gap = 2, w_full = true }
					table.insert(col, row)
				end
				table.insert(row, cell(L, item, item.name == cur, props.weight, props.pick))
			end
			for i, r in col do
				if type(i) == "number" then
					col[i] = ui.row(r)
				end
			end
			-- seven rows show, the rest scroll (clipped to the box)
			return ui.scroll { id = "icon-browser-grid", w_full = true, shrink = 0, max_h = 196, ui.column(col) }
		end)({})
		local fams = {}
		for _, f in Catalog.families() do
			table.insert(fams, { value = f.id, label = f.label, tip = `{f.label} icons ({f.count})` })
		end
		local weights = {}
		for _, w in Catalog.WEIGHTS do
			table.insert(weights, { value = w.value, label = w.label, tip = `{w.label} weight` })
		end
		local known = cur ~= nil and Catalog.has(cur)
		return ui.column {
			id = "icon-browser",
			w_full = true,
			gap = 6,
			font = Look.UI,
			ui.row {
				w_full = true,
				h = 28,
				items = "center",
				rounded = 8,
				bg = L.field,
				ui.div { w = 24, shrink = 0, items = "center", justify = "center", color = L.pre, Kit.icon("search", 13) },
				ui.input {
					id = "icon-browser-search",
					label = "Search icons",
					value = function(): string
						return query:peek()
					end,
					placeholder = "Search icons",
					placeholder_color = L.pre,
					on_change = function(t: string)
						query:set(t)
					end,
					on_commit = function(t: string)
						query:set(t)
						local first = Catalog.search(t, family:peek(), 1)[1]
						if first and t ~= "" then
							props.pick(first.name)
						end
					end,
					grow = 1,
					min_w = 0,
					w = "auto",
					h = 26,
					px = 0,
					pr = 8,
					bg = "#00000000",
					border = 0,
					focus = { outline = 0 },
					color = L.val,
					text_size = 12,
					font = Look.UI,
				},
			},
			Kit.seg(L, {
				value = function(): any
					return family:get()
				end,
				options = fams,
				commit = function(v: any)
					family:set(v)
				end,
			}),
			grid,
			ui.row {
				w_full = true,
				gap = 6,
				items = "center",
				Kit.text(L, if cur == nil then "Mixed" elseif known then cur else `{cur} (not available offline)`, { size = 12, color = if cur ~= nil and not known then L.danger or L.pre else L.pre, truncate = true, grow = 1 }),
			},
			Kit.seg(L, {
				value = function(): any
					local w = props.weight
					return if w == nil then 400 else w
				end,
				options = weights,
				commit = function(v: any)
					props.set_weight(if v == 400 then nil else v)
				end,
			}),
		}
	end)({})
end

return M
