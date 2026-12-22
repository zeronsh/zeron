--!nonstrict
-- Lane 23 + lane 22 combined deck PDF probe, run by tests/p23_deck_pdf_test.py
-- from the root of a plugin copy assembled with lanes 01, 22 and 23.
-- A two-page document: the editor is on "Cover" while the deck of "Talk" is
-- exported. Talk has repeated frame names, a custom deck order that differs
-- from layer order, and a skipped slide. Exports through lane 22's headless
-- `Delivery.export` and its window `VX.pdf` with exactly the arguments the
-- Slides tab passes, then prints each PDF (base64) and what to expect.
local Text = require("./engine/text")
local Fonts = require("./engine/vx_fonts")
local VText = require("./engine/vx_text")
local Font = require("./engine/vx_font")
local Delivery = require("./engine/vx_delivery")
local Deck = require("./engine/deck")
local SlidesPdf = require("./tab/slides_pdf")
local VX = require("./tab/vx_export")

local function measure(s: string, o: any): (number, number)
	local face = Fonts.face(o.font, o.weight, o.italic)
	local it = { box = { w = o.width or 1e6, h = 0 }, text = { s = s, size = o.size, lh = o.line_height or o.size * 1.3, ls = o.letter_spacing or 0, wrap = o.width, align = "left", font = o.font } }
	local lay = VText.layout(it, face, nil)
	local w = 0
	for _, l in lay.lines do
		w = math.max(w, l.w)
	end
	return w, #lay.lines * (o.line_height or o.size * 1.3)
end
Text.use(measure)

local function slide(id: string, name: string, page: string, x: number, w: number, h: number, words: string, extra: any?): any
	local kids = { { type = "text", id = id .. "-t", x = 24, y = 24, content = words, fontFamily = "Geist", fontSize = 28, fill = "#111111" } }
	for _, k in extra or {} do
		table.insert(kids, k)
	end
	return { type = "frame", id = id, name = name, page = page, x = x, y = 0, width = w, height = h, fill = "#FFFFFF", children = kids }
end

local doc = {
	version = "2.0",
	pages = { { id = "p1", name = "Cover" }, { id = "p2", name = "Talk" } },
	children = {
		slide("cover", "Title", "p1", 0, 400, 300, "Cover page"),
		slide("t1", "Title", "p2", 0, 640, 360, "Opening line", {
			-- a nested frame stays inside its slide
			{ type = "frame", id = "inner", name = "Inner", x = 300, y = 200, width = 200, height = 100, fill = "#DDEEFF",
				children = { { type = "text", id = "inner-t", x = 10, y = 10, content = "Nested words", fontFamily = "Geist", fontSize = 16, fill = "#222222" } } },
		}),
		slide("ag", "Agenda", "p2", 700, 800, 450, "Agenda items"),
		slide("t2", "Title", "p2", 1600, 960, 540, "Closing line"),
		slide("notes", "Notes", "p2", 2600, 500, 300, "Skipped notes"),
	},
}

-- the deck order (not layer order) and a skipped slide, as the Slides tab stores them
local v, err = Deck.apply(doc, { order = { "cover", "t2", "notes", "ag", "t1" } })
assert(v ~= nil, err)
doc.slides = if v == "__null" then nil else v
v, err = Deck.apply(doc, { skip = { "notes" }, value = true })
assert(v ~= nil, err)
doc.slides = if v == "__null" then nil else v

local function emit(k: string, s: string)
	print("@@" .. k)
	print(s)
	print("@@end")
end

-- the Slides panel's rows for page "Talk" while the editor shows "Cover"
local rows = Deck.deck(doc, { page = "p2" }, { all = true })
local shown = {}
for _, r in rows do
	if not r.skip then
		table.insert(shown, r)
	end
end
local function names(list: { any }): string
	local out = {}
	for _, r in list do
		table.insert(out, `{r.id}:{r.name}:{r.w or r.width}x{r.h or r.height}`)
	end
	return table.concat(out, ",")
end
local ids, labels = {}, SlidesPdf.labels(shown)
for _, r in shown do
	table.insert(ids, r.id)
end
emit("deck", names(shown) .. "\nlabels=" .. table.concat(labels, ","))

-- selected subset in non-tree order: selection {t1, t2} exports in deck order t2, t1
local picked = Deck.pick(shown, { "t1", "t2" })
local sel_ids = {}
for _, r in picked do
	table.insert(sel_ids, r.id)
end
local sel_labels = SlidesPdf.labels(picked)
emit("selected", table.concat(sel_ids, ",") .. "\nlabels=" .. table.concat(sel_labels, ","))

local held = { did = "d1", doc = doc }
Delivery.bind({ zeron = { measure_text = measure }, held = function(did)
	if did ~= "d1" then
		error("not_found: no Design " .. did, 0)
	end
	return held
end })

-- 1. headless (agents, lane 25's design_export)
local r = Delivery.export({ did = "d1", ids = ids, format = "pdf", title = "Talk deck", labels = labels, bookmarks = true })
assert(not r.error, r.error)
emit("headless", r.files[1].base64)
emit("headless_meta", `name={r.files[1].name} pages={r.pages} warnings={table.concat(r.warnings or {}, "|")}`)

-- 2. the window path, with the Slides tab's own arguments (tab/slides.luau M.export_pdf)
local function promise(val: any, e: any?): any
	return { await = function()
		if e then
			error(e, 0)
		end
		return val
	end }
end
local files: { [string]: { any } } = {}
local fake_ui: any = {
	save_file = function(o: any)
		return promise({ path = "out/" .. o.name, name = o.name })
	end,
	write_file = function(file: any, data: any, o: any?)
		local list = files[file.path]
		if not list or not (o and o.append) then
			list = {}
			files[file.path] = list
		end
		table.insert(list, data)
		return promise(nil)
	end,
	render_canvas = function()
		return promise(nil)
	end,
}
local routes = {
	vx_export = Delivery.start, vx_piece = Delivery.piece, vx_finish = Delivery.finish,
	vx_part = Delivery.part, vx_cancel = Delivery.cancel,
}
VX.use({ ui = fake_ui, service = function()
	return { call = function(_, name: string, args: any)
		local ok, res = pcall(routes[name], args)
		return if ok then promise(res) else promise(nil, res)
	end }
end })
local ctx = {
	source = { did = "d1" },
	selection = function()
		return { "t1", "t2" }
	end,
	api = function()
		return { render_layer = function()
			return nil, "no canvas in the probe"
		end }
	end,
	toast = function() end,
}
local function bytes_of(list: { any }): string
	local out = {}
	for _, d in list do
		table.insert(out, if type(d) == "table" then Font.unbase64(d.base64) else d)
	end
	return table.concat(out)
end
local w = VX.pdf(ctx, { ids = ids, name = "Slides", title = "Slides", bookmarks = true, labels = labels })
emit("window", Font.base64(bytes_of(files[w.file.path])))
emit("window_meta", `file={w.file.path} note={tostring(w.note)}`)
local ws = VX.pdf(ctx, { ids = sel_ids, name = "Selected", title = "Selected", bookmarks = true, labels = sel_labels })
emit("window_selected", Font.base64(bytes_of(files[ws.file.path])))
