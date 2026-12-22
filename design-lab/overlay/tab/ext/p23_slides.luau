--!nonstrict
-- Lane 23 window extension (reports/CONTRACT-01.md): slides and web delivery.
-- Palette: Present slides, Export slides as PDF (all, selected), Skip or
-- show the selected slides, Move slide earlier or later, Export as HTML
-- (selection, page, document), Copy HTML. Context menu on slide frames.
-- Inspector: "Slide" for a selected slide frame, "HTML delivery" for any
-- selection. No new keys: the presenter's keys work only while presenting.
local ui = require("../pointer").ui
local Slides = require("../slides")
local WebExport = require("../web_export")
local Deck = require("../../engine/deck")
local Look = require("../look")

local M = { id = "23-slides" }

local function slide_rows(ctx: any): { any }
	return Slides.rows(ctx.source)
end

-- The selected ids that are slides (deck order).
local function selected_slides(ctx: any): { any }
	return Deck.pick(slide_rows(ctx), ctx.selection())
end

local function is_slide(ctx: any, id: string): any?
	for _, r in slide_rows(ctx) do
		if r.id == id then
			return r
		end
	end
	return nil
end

local function neighbour_move(ctx: any, id: string, step: number)
	local list = slide_rows(ctx)
	for i, r in list do
		if r.id == id then
			local j = i + step
			if j < 1 or j > #list then
				return
			end
			local before = if step < 0 then list[j].id elseif list[j + 1] then list[j + 1].id else nil
			Slides.edit(ctx.source, { move = { id }, before = before }, if step < 0 then "Move slide earlier" else "Move slide later")
			return
		end
	end
end

local function skip(ctx: any, value: boolean)
	local ids = {}
	for _, r in selected_slides(ctx) do
		table.insert(ids, r.id)
	end
	if #ids > 0 then
		Slides.edit(ctx.source, { skip = ids, value = value }, if value then "Skip slides" else "Show slides")
	end
end

function M.actions(ctx: any, add: any)
	-- (keep the deck fresh for the rows' `why`)
	Slides.refresh_soon(ctx.source)
	add({ section = "View", label = "Present slides", icon = "play", run = function()
		Slides.present(ctx.source, nil)
	end })
	add({ section = "Export", label = "Export slides as PDF", icon = "download", run = function()
		Slides.export_pdf({ source = ctx.source, api = ctx.api, ctx = ctx })
	end })
	add({ section = "Export", label = "Export selected slides as PDF", icon = "download",
		why = function(): string?
			return if #selected_slides(ctx) == 0 then "Select slides first" else nil
		end,
		run = function()
			Slides.export_pdf({ source = ctx.source, api = ctx.api, ctx = ctx, selected = true })
		end })
	add({ section = "Arrange", label = "Skip selected slides", icon = "eyeOff",
		why = function(): string?
			return if #selected_slides(ctx) == 0 then "Select slides first" else nil
		end,
		run = function()
			skip(ctx, true)
		end })
	add({ section = "Arrange", label = "Show skipped slides", icon = "eye",
		why = function(): string?
			return if #selected_slides(ctx) == 0 then "Select slides first" else nil
		end,
		run = function()
			skip(ctx, false)
		end })
	add({ section = "Arrange", label = "Move slide earlier", icon = "chevLeft",
		why = function(): string?
			return if #selected_slides(ctx) ~= 1 then "Select one slide" else nil
		end,
		run = function()
			local s = selected_slides(ctx)[1]
			if s then
				neighbour_move(ctx, s.id, -1)
			end
		end })
	add({ section = "Arrange", label = "Move slide later", icon = "chevRight",
		why = function(): string?
			return if #selected_slides(ctx) ~= 1 then "Select one slide" else nil
		end,
		run = function()
			local s = selected_slides(ctx)[1]
			if s then
				neighbour_move(ctx, s.id, 1)
			end
		end })
	add({ section = "Arrange", label = "Reset slide order", icon = "undo", run = function()
		Slides.edit(ctx.source, { reset = true }, "Reset slide order")
	end })
	add({ section = "Export", label = "Export selection as HTML", icon = "code",
		why = function(): string?
			return if #ctx.selection() == 0 then "Nothing selected" else nil
		end,
		run = function()
			WebExport.run(ctx, { ids = ctx.selection() })
		end })
	add({ section = "Export", label = "Export page as HTML", icon = "code", run = function()
		WebExport.run(ctx, { scope = "page", page = Slides.current_page(ctx.source) })
	end })
	add({ section = "Export", label = "Export document as HTML", icon = "code", run = function()
		WebExport.run(ctx, { scope = "document" })
	end })
	add({ section = "Export", label = "Copy selection as HTML page", icon = "copy",
		why = function(): string?
			return if #ctx.selection() == 0 then "Nothing selected" else nil
		end,
		run = function()
			WebExport.run(ctx, { ids = ctx.selection(), copy = true })
		end })
end

function M.context_menu(ctx: any, ids: { string }, add: any, sep: any)
	if #ids == 0 then
		add("Present slides", nil, function()
			Slides.present(ctx.source, nil)
		end)
		return
	end
	local slides = Deck.pick(slide_rows(ctx), ids)
	if #slides == 0 then
		return
	end
	if #slides == 1 then
		add("Present from here", nil, function()
			Slides.present(ctx.source, slides[1].id)
		end)
	end
	local all_skipped = true
	for _, s in slides do
		if not s.skip then
			all_skipped = false
		end
	end
	add(if all_skipped then "Show in presentation" else "Skip in presentation", nil, function()
		skip(ctx, not all_skipped)
	end)
	add(if #slides == 1 then "Export slide as PDF" else `Export {#slides} slides as PDF`, nil, function()
		Slides.export_pdf({ source = ctx.source, api = ctx.api, ctx = ctx, selected = true })
	end)
end

local function slide_section(ctx: any, r: any): Node
	local L, Kit = ctx.L, ctx.Kit
	local shown = 0
	for _, s in slide_rows(ctx) do
		if not s.skip then
			shown += 1
		end
	end
	return Kit.section(L, if r.number then `Slide {r.number} of {shown}` else "Skipped slide", {
		Kit.icon_btn(L, { id = "slide-earlier", icon = "chevLeft", label = "Move slide earlier", on_click = function()
			neighbour_move(ctx, r.id, -1)
		end }),
		Kit.icon_btn(L, { id = "slide-later", icon = "chevRight", label = "Move slide later", on_click = function()
			neighbour_move(ctx, r.id, 1)
		end }),
	}, {
		ui.row {
			w_full = true,
			gap = 6,
			Kit.button(L, { id = "slide-present", label = "Present from here", icon = "play", grow = 1, on_click = function()
				Slides.present(ctx.source, r.id)
			end }),
			Kit.icon_btn(L, {
				id = "slide-skip",
				size = 28,
				icon = if r.skip then "eyeOff" else "eye",
				label = if r.skip then "Show in presentation" else "Skip in presentation",
				on = r.skip,
				on_click = function()
					Slides.edit(ctx.source, { skip = { r.id }, value = not r.skip }, if r.skip then "Show slide" else "Skip slide")
				end,
			}),
		},
		ui.text { if r.skip then "Skipped in presentation" else "", text_size = 11, color = L.muted, font = Look.UI },
	})
end

function M.inspector(ctx: any, ids: { string }): Node?
	if #ids == 0 then
		return nil
	end
	local parts = {}
	if #ids == 1 then
		local st = Slides.states(ctx.source)
		Slides.refresh_soon(ctx.source)
		-- (rebuilt as the deck or the selection changes: a skip, a move, a rename,
		-- another slide picked. The presence outlives this call, so both functions
		-- read the live selection and the key, never this call's `ids`.)
		table.insert(parts, ui.presence(function(): string
			local _ = st.deck:get()
			local sel = (ctx.source.selection and ctx.source.selection:get()) or ids
			local r = if #sel == 1 then is_slide(ctx, sel[1]) else nil
			return if r then `{r.id}:{r.index}:{r.number}:{#slide_rows(ctx)}:{r.skip and 1 or 0}` else "none"
		end, function(key: string): Node
			local r = if key ~= "none" then is_slide(ctx, string.match(key, "^([^:]+)") or "") else nil
			return if r then slide_section(ctx, r) else ui.div {}
		end, { w_full = true }))
	end
	table.insert(parts, WebExport.Section(ctx, ids))
	return ui.column { id = "p23-inspector", w_full = true, table.unpack(parts) }
end

return M
