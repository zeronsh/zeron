--!nocheck
-- Lane 21 service calls end to end inside a private harness (see run.sh):
-- the assembled plugin's engine with engine/designs.luau and engine/images.luau
-- swapped for in-memory fakes, everything else real (Edit, Ops, the file format, SVG,
-- Resolve/Layout and, when present, lane 02's doc_pages).
--   cd HARNESS && luau service_test.luau
local Ext = require("./engine/ext/p21_figma")
local Designs = require("./engine/designs")
local Images = require("./engine/images")
local Resolve = require("./engine/resolve")
local Layout = require("./engine/layout")
-- zgx's shaper isn't here: a fixed-advance measure (0.6 em, one line per \n)
require("./engine/text").use(function(s, o)
	local lines, widest = 0, 0
	for line in (s .. "\n"):gmatch("([^\n]*)\n") do
		lines += 1
		widest = math.max(widest, utf8.len(line) or #line)
	end
	local size = o.size or 14
	local w = widest * size * 0.6
	if o.width and w > o.width then
		lines += math.ceil(w / o.width) - 1
		w = o.width
	end
	return w, lines * (o.line_height or size * 1.2)
end)
local okPages, Pages = pcall(function() return require("./engine/doc_pages") end)
if not okPages or type(Pages) ~= "table" or not Pages.ensure then
	Pages = nil
end
local RAW = require("./fx/raw_fig")
local ZIP = require("./fx/zip_fig")
local OLD = require("./fx/old_fig")
local CLIP = require("./fx/clipboard_luau")
local BADIMG = require("./fx/badimg_fig")
local BOMBS = require("./fx/bombs")
local Ops = require("./engine/ops")
local Edit = require("./engine/edit")
local DesignFile = require("./engine/design_file")

local passed, failed = 0, 0
local function check(name, ok, msg)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(msg))
	end
end

-- ── the service world ───────────────────────────────────────────────────
local handlers, tools, events, changed = {}, {}, {}, {}
local clock = 1000
local z = {
	sleep = function()
		return { await = function() end }
	end,
	test_clock = function()
		return clock
	end,
	tool = function(t)
		tools[t.name] = t.run
	end,
}
local locked = {}
local env = {
	zeron = z,
	serve = function(name, fn, safe)
		handlers[name] = function(args)
			if args.did and not safe then
				assert(not locked[args.did], "re-entered exclusive for " .. args.did)
				locked[args.did] = true
				local ok, res = pcall(fn, args)
				locked[args.did] = nil
				if not ok then
					error(res, 0)
				end
				return res
			end
			return fn(args)
		end
	end,
	emit = function(name, data)
		table.insert(events, { name = name, data = data })
	end,
	held = function(did)
		return Designs.get(did)
	end,
	exclusive = function(did, fn, ...)
		assert(not locked[did], "re-entered exclusive for " .. did)
		locked[did] = true
		local res = table.pack(pcall(fn, ...))
		locked[did] = nil
		if not res[1] then
			error(res[2], 0)
		end
		return table.unpack(res, 2, res.n)
	end,
	tell_changed = function(d, c, by, label, chat, flash, made)
		table.insert(changed, { did = d.did, version = c.version, label = label, ids = made })
	end,
}
Ext.install(env)

local function call(name, args)
	local ok, res = pcall(handlers[name], args)
	return ok, res
end

local function walk(list, f)
	for _, n in list or {} do
		f(n)
		walk(n.children, f)
	end
end
local function named(doc, name)
	local hit
	walk(doc.children, function(n)
		if not hit and n.name == name then
			hit = n
		end
	end)
	return hit
end
local function renders(doc)
	local ok, err = pcall(function()
		local r = Resolve.new(doc, nil)
		local roots = r:roots(doc)
		Layout.run(roots)
		for _, n in roots do
			assert(n.__box, "no box for " .. tostring(n.id))
		end
	end)
	return ok, err
end

-- an edit as the window makes it: one draft, one undo step
local function edit(d, ops, label)
	local draft = Edit.draft(d)
	local ok, err = pcall(Ops.run, draft, ops)
	if not ok then
		Designs.rollback(d)
		error(if type(err) == "table" and err.draft_error then err.draft_error else err, 0)
	end
	draft:finish()
	Designs.commit(d, label or "Edit", "person")
end
-- the resolved (drawn) node with this id
local function drawn(doc, id)
	local r = Resolve.new(doc, nil)
	local hit
	local function walk2(list)
		for _, n in list or {} do
			if n.id == id then
				hit = n
			end
			walk2(n.children)
		end
	end
	walk2(r:roots(doc))
	return hit
end
-- save as design file and open again
local function reopen(doc)
	local file_fields, w1 = DesignFile.toDesignFile(doc, {})
	assert(file_fields, "toDesignFile: " .. tostring(w1 and w1[1]))
	local back, w2 = DesignFile.fromDesignFile(file_fields, {})
	assert(back, "fromDesignFile: " .. tostring(w2 and w2[1]))
	return back, file_fields
end

-- a design as text, keys sorted, to tell "unchanged"
local function dump(v)
	if type(v) ~= "table" then
		return if type(v) == "string" then string.format("%q", v) else tostring(v)
	end
	local ks = {}
	for k in v do
		table.insert(ks, k)
	end
	table.sort(ks, function(a, b)
		return tostring(a) < tostring(b)
	end)
	local parts = {}
	for _, k in ks do
		table.insert(parts, tostring(k) .. "=" .. dump(v[k]))
	end
	return "{" .. table.concat(parts, ",") .. "}"
end
local function designCount()
	local n = 0
	for _ in Designs._store do
		n += 1
	end
	return n
end

for name in { fig_scan = 1, fig_cancel = 1, fig_import = 1, fig_paste = 1, fig_report = 1 } do
	check("serves " .. name, handlers[name] ~= nil)
end
check("agent tool", tools.design_import_figma ~= nil)
print("page model: " .. (if Pages then "doc_pages" else "none (pages side by side)"))

-- ── 139: scan, pick pages ───────────────────────────────────────────────
local ok, scan = call("fig_scan", { base64 = ZIP, name = "Marketing.fig" })
check("scan zip", ok and scan.ticket and #scan.pages == 2 and scan.images == 1, scan)
check("page names", ok and scan.pages[1].name == "Cover" and scan.pages[2].name == "Components")
check("page layer counts", ok and scan.pages[1].layers == 7, ok and scan.pages[1].layers)
check("kind", ok and scan.kind == "design")

local okBad, badScan = call("fig_scan", { base64 = "bm90IGEgZmlnbWEgZmlsZQ==", name = "x.fig" })
check("rejects junk", not okBad and tostring(badScan):find("Not a readable Figma file", 1, true), badScan)
local okEmpty = call("fig_scan", {})
check("rejects empty", not okEmpty)

-- unknown page selection
local okNone, none = call("fig_import", { ticket = scan.ticket, pages = { "Nope" }, destination = "new" })
check("no matching page", not okNone and tostring(none):find("Choose at least one page", 1, true), none)

-- ── 138: new design from all pages, images, styles, report ──────────────
local okNew, res = call("fig_import", { ticket = scan.ticket, destination = "new" })
check("import new", okNew and type(res.did) == "string", res)
if okNew then
	local d = Designs.get(res.did)
	check("design name", d.name == "Marketing.fig", d.name)
	check("ticket consumed", not call("fig_import", { ticket = scan.ticket, destination = "new" }))
	local hero = named(d.doc, "Hero")
	check("layout kept", hero and hero.layout == "vertical", hero and hero.layout)
	check("source id kept", hero and hero.metadata and hero.metadata.figma == "1:2", hero and hero.metadata and hero.metadata.figma)
	local photo = named(d.doc, "Photo")
	local url = photo and type(photo.fill) == "table" and photo.fill.url
	check("image linked", url and Images.links(res.did)[url] ~= nil, url)
	check("no missing images", res.images == nil, res.images)
	check("style as token", d.doc.tokens and d.doc.tokens["Brand/Primary"] ~= nil)
	check("main component reusable", named(d.doc, "Button") and named(d.doc, "Button").reusable == true)
	-- the instance on Cover stays linked to its component on Components
	local buy = named(d.doc, "Buy button")
	check("instance linked across pages", buy and buy.type == "instance", buy and buy.type)
	check("linked summary", table.find(res.summary, "1 instance linked to its component") ~= nil, res.summary[2])
	-- edits: the main component, then the instance's own override; then save and reopen
	local btn = named(d.doc, "Button")
	local label = btn and btn.children and btn.children[1]
	check("override kept on the instance", buy and label and type(buy.descendants) == "table"
		and buy.descendants[label.id] and buy.descendants[label.id].content == "Buy now", buy and buy.ref)
	local okE1, e1 = pcall(edit, d, { { op = "set", id = btn.id, prop = "fill", value = "#16a34aff" } }, "Recolour")
	check("main component edited", okE1, e1)
	local dbuy = drawn(d.doc, buy.id)
	check("instance follows its component", dbuy and dbuy.fill == "#16a34aff", dbuy and dbuy.fill)
	local okE2, e2 = pcall(edit, d, { { op = "text", id = buy.id .. "/" .. label.id, text = "Order" } }, "Edit text")
	check("override edited through the instance", okE2 and buy.descendants[label.id].content == "Order"
		and label.content == "Button", e2)
	local dlabel = drawn(d.doc, buy.id .. "/" .. label.id)
	check("drawn override", dlabel and dlabel.content == "Order", dlabel and dlabel.content)
	local okR2, back = pcall(reopen, d.doc)
	check("saves and reopens", okR2, back)
	if okR2 then
		local rbuy, rbtn = named(back, "Buy button"), named(back, "Button")
		check("reopened instance still linked", rbuy and rbuy.type == "instance" and rbuy.ref == rbtn.id, rbuy and rbuy.type)
		check("reopened override", rbuy and type(rbuy.descendants) == "table"
			and rbuy.descendants[rbtn.children[1].id] and rbuy.descendants[rbtn.children[1].id].content == "Order")
		check("reopened component edit", rbtn and rbtn.fill == "#16a34aff" and rbtn.children[1].content == "Button")
		local rcard = named(back, "Card copy")
		check("reopened mixed text", rcard and rcard.layout == "vertical" and #rcard.children == 3
			and rcard.children[1].children[2].content == "$5", rcard and rcard.type)
		local rd = drawn(back, rbuy.id .. "/" .. rbtn.children[1].id)
		check("reopened drawn override", rd and rd.content == "Order", rd and rd.content)
		check("reopened Figma ids", rbuy.metadata and rbuy.metadata.figma == "1:5")
		local okRR, again = pcall(reopen, back)
		check("second save changes nothing", okRR and dump(again) == dump(back), okRR or again)
	end
	local sale = named(d.doc, "Sale line")
	check("mixed text row", sale and sale.type == "frame" and #sale.children == 3 and sale.children[2].content == "$19",
		sale and sale.type)
	local lib = named(d.doc, "Library card")
	check("unresolved link kept", lib and lib.metadata and lib.metadata.unresolved == true and lib.metadata.component == "9:99")
	check("report unresolved", #res.report.unresolved == 1)
	check("summary lines", type(res.summary) == "table" and #res.summary > 0)
	local okR, rep = call("fig_report", { did = res.did })
	check("report saved", okR and rep.report and rep.report.source == "Marketing.fig" and #rep.report.unresolved == 1, rep)
	local okRender, why = renders(d.doc)
	check("imported design lays out", okRender, why)
	if Pages then
		check("pages made", d.doc.pages and #d.doc.pages == 2 and d.doc.pages[1].name == "Cover", d.doc.pages and #d.doc.pages)
		local comp = named(d.doc, "Button")
		local top
		for _, r in d.doc.children do
			walk({ r }, function(n)
				if n == comp then
					top = r
				end
			end)
		end
		check("roots on their page", top and top.page == d.doc.pages[2].id, top and top.page)
	else
		local cover, comps = named(d.doc, "Hero"), named(d.doc, "Button")
		check("pages side by side", cover and comps and comps.x > cover.x, comps and comps.x)
	end
	check("designs event", events[#events] and events[#events].name == "designs")
end

-- one page only, raw fig-kiwi (no images in a raw file → reported missing)
local _, scan2 = call("fig_scan", { base64 = RAW, name = "canvas.fig" })
local okOne, one = call("fig_import", { ticket = scan2.ticket, pages = { 2 }, destination = "new", name = "Just components" })
check("import one page", okOne and Designs.get(one.did).name == "Just components", one)
if okOne then
	local d = Designs.get(one.did)
	check("only that page", named(d.doc, "Hero") == nil and named(d.doc, "Button") ~= nil)
end
local _, scan3 = call("fig_scan", { base64 = RAW, name = "canvas.fig" })
local okRaw, raw = call("fig_import", { ticket = scan3.ticket, pages = { "Cover" }, destination = "new" })
check("raw file images missing", okRaw and raw.images and #raw.images == 1, okRaw and raw.images)

-- older DEFLATE files
local okOld, old = call("fig_scan", { base64 = OLD, name = "old.fig" })
check("deflate file scans", okOld and old.version == 20, okOld and old.version)

-- ── into an open design: new pages / this page, one undo step ───────────
local target = Designs.create("Board", { version = "1.0", children = {
	{ id = "mine", type = "frame", name = "Mine", x = 0, y = 0, width = 300, height = 200, children = {} },
} })
local _, scan4 = call("fig_scan", { base64 = ZIP, name = "Marketing.fig" })
local v0 = target.version
local okInto, into = call("fig_import", { ticket = scan4.ticket, destination = "pages", did = target.did })
check("import as pages", okInto and into.ids and #into.ids > 0, into)
if okInto then
	check("one step", target.version == v0 + 1 and #target.steps == 1 and target.steps[1].label == "Import from Figma")
	check("change told", changed[#changed].label == "Import from Figma" and #changed[#changed].ids == #into.ids)
	check("own layer untouched", target.doc.children[1].id == "mine" and target.doc.children[1].x == 0)
	local hero = named(target.doc, "Hero")
	check("source id survives new ids", hero and hero.id ~= "f1_2" and hero.metadata.figma == "1:2",
		hero and hero.metadata and hero.metadata.figma)
	check("images linked into design", #Images.missing(target.doc, Images.links(target.did)) == 0)
	local ibuy = named(target.doc, "Buy button")
	-- the component came along: the instance points at its new id and new layer ids
	local ibtn = named(target.doc, "Button")
	check("instance linked after new ids", ibuy and ibuy.type == "instance" and ibtn and ibuy.ref == ibtn.id
		and ibtn.id ~= "f2_10", ibuy and ibuy.ref)
	local ilabel = ibtn and ibtn.children and ibtn.children[1]
	check("override follows new ids", ilabel and ibuy.descendants and ibuy.descendants[ilabel.id]
		and ibuy.descendants[ilabel.id].content == "Buy now", ibuy and ibuy.descendants and next(ibuy.descendants))
	local dl = ilabel and drawn(target.doc, ibuy.id .. "/" .. ilabel.id)
	check("pasted instance draws its override", dl and dl.content == "Buy now", dl and dl.content)
	if Pages then
		check("new pages added", target.doc.pages and #target.doc.pages == 3, target.doc.pages and #target.doc.pages)
		check("existing root on first page", target.doc.children[1].page == target.doc.pages[1].id)
	else
		check("placed beside", hero and hero.x >= 300, hero and hero.x)
	end
	local okRender, why = renders(target.doc)
	check("lays out after import", okRender, why)
	Designs.undo(target)
	check("undo removes import", #target.doc.children == 1 and named(target.doc, "Hero") == nil)
end

local _, scan5 = call("fig_scan", { base64 = ZIP, name = "Marketing.fig" })
local okPage, onPage = call("fig_import", { ticket = scan5.ticket, destination = "page", pages = { 1 }, did = target.did,
	at = { x = 1000, y = 50 } })
check("import into this page", okPage and #onPage.ids == 8, if okPage then #onPage.ids else onPage)
if okPage then
	local first = target.doc.children[2]
	check("placed at", first and first.x == 1000 and first.y == 50, first and `{first.x},{first.y}`)
end
if okPage then
	local cbuy
	for _, id in onPage.ids do
		walk({ (function()
			for _, r in target.doc.children do
				if r.id == id then
					return r
				end
			end
			return nil
		end)() }, function(n)
			if n.name == "Buy button" then
				cbuy = n
			end
		end)
	end
	check("without its component an instance stays a copy", cbuy and cbuy.type == "frame"
		and cbuy.metadata.component == "2:10", cbuy and cbuy.type)
end
local okBadDest = call("fig_import", { ticket = scan5.ticket, destination = "sideways", did = target.did })
check("bad destination refused", not okBadDest)

-- the page chosen at scan time is gone by import time
if Pages then
	local _, scanP = call("fig_scan", { base64 = ZIP, name = "Marketing.fig" })
	local okGone, gone = call("fig_import", { ticket = scanP.ticket, destination = "page", pages = { 1 }, did = target.did,
		page = "page-that-was-deleted" })
	check("import onto a deleted page still lands", okGone and #gone.ids == 8, gone)
	if okGone then
		local valid = {}
		for _, pg in target.doc.pages do
			valid[pg.id] = true
		end
		local allValid = true
		for _, id in gone.ids do
			for _, r in target.doc.children do
				if r.id == id and not valid[r.page or ""] then
					allValid = false
				end
			end
		end
		check("on a page that exists", allValid)
	end
	-- the file's pages are picked by id or name; a name that no longer matches is refused
	local _, scanN = call("fig_scan", { base64 = ZIP, name = "Marketing.fig" })
	local okN, errN = call("fig_import", { ticket = scanN.ticket, destination = "page", pages = { "Renamed" }, did = target.did })
	check("renamed Figma page refused", not okN and tostring(errN):find("Choose at least one page", 1, true), errN)
end

-- ── failures leave everything as it was ─────────────────────────────────
do
	local before, vBefore, nDesigns = dump(target.doc), target.version, designCount()
	local linksBefore = dump(Images.links(target.did))
	local nSteps = #target.steps
	-- the edit itself fails half way
	local _, scanF = call("fig_scan", { base64 = ZIP, name = "Marketing.fig" })
	local run = Ops.run
	Ops.run = function(draft, ops)
		run(draft, ops)
		error("injected failure", 0)
	end
	local okF, errF = call("fig_import", { ticket = scanF.ticket, destination = "page", did = target.did })
	Ops.run = run
	check("failed import reported", not okF and tostring(errF):find("injected failure", 1, true), errF)
	check("failed import: document unchanged", dump(target.doc) == before and target.version == vBefore
		and #target.steps == nSteps)
	check("failed import: no pictures linked", dump(Images.links(target.did)) == linksBefore)
	check("failed import: lock released", next(locked) == nil)
	-- unreadable and oversized files never reach a design
	for name, data in { huge_schema = BOMBS.huge_schema, zip_cut = BOMBS.zip_cut, zip_local_bad = BOMBS.zip_local_bad,
		kiwi_bomb = BOMBS.kiwi } do
		local okB, errB = call("fig_scan", { base64 = data, name = name .. ".fig" })
		check(name .. " refused", not okB and tostring(errB):find("Not a readable Figma file", 1, true), errB)
	end
	local t0 = os.clock()
	local okBig, big = call("fig_scan", { base64 = string.rep("A", 40 * 1048576 // 3 * 4 + 12), name = "big.fig" })
	check("oversized file refused before decoding", not okBig and tostring(big):find("40 MB", 1, true)
		and os.clock() - t0 < 1, big)
	local okBigTool, bigTool = pcall(tools.design_import_figma, { base64 = string.rep("A", 40 * 1048576 // 3 * 4 + 12) })
	check("tool refuses oversized file", not okBigTool and tostring(bigTool):find("40 MB", 1, true), bigTool)
	-- a paste that can't be read
	local okP, errP = call("fig_paste", { did = target.did, html = '<span data-buffer="<!--(figma)AAAA(/figma)-->"></span>' })
	check("unreadable paste refused", not okP, errP)
	check("nothing changed", dump(target.doc) == before and target.version == vBefore and designCount() == nDesigns
		and dump(Images.links(target.did)) == linksBefore)
end

-- a picture the file holds that isn't one
do
	local _, scanI = call("fig_scan", { base64 = BADIMG, name = "Broken picture.fig" })
	local okI, resI = call("fig_import", { ticket = scanI.ticket, destination = "new" })
	check("broken picture imports", okI and resI.did, resI)
	if okI then
		check("broken picture listed missing", resI.images and #resI.images == 1, resI.images)
		local hasNote = false
		for _, n in resI.report.notes do
			if n.code == "images-unreadable" then
				hasNote = true
			end
		end
		check("broken picture noted", hasNote)
	end
end

-- ── 140: Figma clipboard, SVG and picture fallbacks ─────────────────────
local paste = Designs.create("Paste", { version = "1.0", children = {} })
local okClip, clip = call("fig_paste", { did = paste.did, html = CLIP })
check("paste figma", okClip and clip.kind == "figma" and #clip.ids > 0, clip)
if okClip then
	check("paste step", paste.steps[#paste.steps].label == "Paste from Figma")
	local any
	walk(paste.doc.children, function(n)
		if n.metadata and n.metadata.figma then
			any = n
		end
	end)
	check("pasted layers keep Figma ids", any ~= nil)
	check("editable text", (function()
		local t
		walk(paste.doc.children, function(n)
			if n.type == "text" then
				t = n
			end
		end)
		return t ~= nil and type(t.content) == "string"
	end)())
	local okRender, why = renders(paste.doc)
	check("pasted layers lay out", okRender, why)
end

local svg = [[<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#ff0000"/></svg>]]
local n0 = #paste.doc.children
local okSvg, sres = call("fig_paste", { did = paste.did, svg = svg, at = { x = 500, y = 0 } })
check("paste svg fallback", okSvg and sres.kind == "svg" and #paste.doc.children == n0 + #sres.ids, sres)
check("svg step", okSvg and paste.steps[#paste.steps].label == "Paste as SVG")

local png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
local okPic, pres = call("fig_paste", { did = paste.did, picture = png })
check("paste picture fallback", okPic and pres.kind == "picture" and #pres.ids == 1, pres)
if okPic then
	local node
	for _, r in paste.doc.children do
		if r.id == pres.ids[1] then
			node = r
		end
	end
	check("picture linked", node and node.fill.type == "image" and Images.links(paste.did)[node.fill.url] ~= nil)
end

local okNothing, nothing = call("fig_paste", { did = paste.did, html = "<p>hello</p>" })
check("nothing to paste", not okNothing and tostring(nothing):find("no Figma layers", 1, true), nothing)
local vBefore = paste.version
local okBroken, broken = call("fig_paste", { did = paste.did,
	html = '<meta charset="utf-8"><span data-buffer="<!--(figma)AAAA(/figma)-->"></span>' })
check("broken clipboard explained", not okBroken and tostring(broken):find("unreadable", 1, true), broken)
check("broken clipboard changes nothing", paste.version == vBefore)
local okNoDid = call("fig_paste", { html = CLIP })
check("paste needs a design", not okNoDid)

-- ── agent tool ──────────────────────────────────────────────────────────
local okList, list = pcall(tools.design_import_figma, { base64 = ZIP, list = true })
check("tool lists pages", okList and #list.pages == 2 and list.ticket, list)
local okTool, tres = pcall(tools.design_import_figma, { base64 = ZIP, pages = { "Components" }, name = "Agent import" })
check("tool imports", okTool and tres.did and Designs.get(tres.did).name == "Agent import", tres)
local okToolInto, tinto = pcall(tools.design_import_figma, { base64 = ZIP, did = paste.did, pages = { 1 } })
check("tool imports into design", okToolInto and #tinto.ids == 8, if okToolInto then #tinto.ids else tinto)
local okToolClip, tclip = pcall(tools.design_import_figma, { html = CLIP, did = paste.did })
check("tool pastes clipboard", okToolClip and tclip.kind == "figma", tclip)
local okToolBad, tbad = pcall(tools.design_import_figma, {})
check("tool explains params", not okToolBad and tostring(tbad):find("bad_params", 1, true), tbad)
check("locks released", next(locked) == nil)

-- tickets expire
local _, scan6 = call("fig_scan", { base64 = RAW })
clock += 16 * 60
call("fig_scan", { base64 = RAW })
local okExpired, expired = call("fig_import", { ticket = scan6.ticket, destination = "new" })
check("ticket expires", not okExpired and tostring(expired):find("no longer open", 1, true), expired)
local _, scan7 = call("fig_scan", { base64 = RAW })
call("fig_cancel", { ticket = scan7.ticket })
check("cancel drops ticket", not call("fig_import", { ticket = scan7.ticket, destination = "new" }))

-- ── components from earlier imports, variable font axes ─────────────────
-- An instance whose component didn't come along links to one already in the
-- design only through Figma's component key (or a clipboard's file key and
-- layer id), only when exactly one component has it, and only when every
-- layer lines up. Everything else stays a copy, with a note saying why.
local KEYED = require("./fx/keyed_fig")
local KEYCHG = require("./fx/keyed_changed_fig")
local UNKEYED = require("./fx/unkeyed_fig")
local CLIPC = require("./fx/clip_component")
local function import(b64, args)
	local okS, sc = call("fig_scan", { base64 = b64, name = "Library.fig" })
	if not okS then
		return false, sc
	end
	args.ticket = sc.ticket
	return call("fig_import", args)
end
local function byId(doc, id)
	local hit
	walk(doc.children, function(n)
		hit = if n.id == id then n else hit
	end)
	return hit
end
local function made(doc, ids, name)
	local hit
	walk(doc.children, function(n)
		if not hit and n.name == name and table.find(ids or {}, n.id) then
			hit = n
		end
	end)
	return hit
end
local function mains(doc, name)
	local list = {}
	walk(doc.children, function(n)
		if n.reusable == true and n.name == name then
			table.insert(list, n)
		end
	end)
	return list
end
local function noted(res, code)
	for _, n in (type(res) == "table" and res.report and res.report.notes) or {} do
		if n.code == code then
			return n.count
		end
	end
	return 0
end
local okLane09 = pcall(function() return require("./engine/type_font_meta") end)
-- No real file tested carries component keys or axis data (real_test checks
-- that): everything here is fixture-only and labelled so.
local fixtureChecks = 0
local function fx(name, ok, msg)
	fixtureChecks += 1
	check("[fixture] " .. name, ok, msg)
end

local okL, lres = import(KEYED, { destination = "new", name = "Library" })
fx("keyed library imports", okL, lres)
local lib = okL and Designs.get(lres.did)
if lib then
	local chip, active = mains(lib.doc, "Chip")[1], mains(lib.doc, "Chip active")[1]
	fx("component keeps its Figma key", chip and chip.metadata.figmaKey == "key:ck-chip", chip and chip.metadata.figmaKey)
	-- variable axes, as lane 09 keeps them (wght is the weight)
	local function axesOk(doc, where)
		local ax, runs = named(doc, "Axis text"), named(doc, "Axis runs")
		fx("weight axis is the weight " .. where, ax and tostring(ax.fontWeight) == "650", ax and ax.fontWeight)
		local fv = ax and ax.fontVariations
		fx("other axes kept " .. where, fv and fv.wdth == 87.5 and fv.slnt == -8 and fv.wght == nil, fv and dump(fv))
		local r = runs and runs.children
		fx("runs keep their own axes " .. where, r and #r == 2 and r[1].fontVariations and r[1].fontVariations.wdth == 110
			and r[2].fontVariations and r[2].fontVariations.wdth == 75, r and dump(r[2].fontVariations))
	end
	axesOk(lib.doc, "(imported)")
	local okBack, back = pcall(reopen, lib.doc)
	fx("library reopens", okBack, back)
	if okBack then
		axesOk(back, "(reopened)")
	end
	fx("lane 09 present or axes kept by the file format alone", okLane09 or (named(lib.doc, "Axis text").fontVariations ~= nil))

	-- repeat import of the instances' page: they link to the components already there
	local before = dump(chip)
	local v1 = lib.version
	local okR, rres = import(KEYED, { destination = "page", did = lib.did, pages = { "Screens" } })
	fx("repeat import", okR, rres)
	local one = okR and made(lib.doc, rres.ids, "Chip one")
	local two = okR and made(lib.doc, rres.ids, "Chip two")
	local label = chip.children[1]
	fx("links to the component already there", one and one.type == "instance" and one.ref == chip.id, one and (one.ref or one.type))
	fx("override keyed by its layer", one and one.descendants and one.descendants[label.id]
		and one.descendants[label.id].content == "Hello", one and dump(one.descendants))
	local dl = one and drawn(lib.doc, one.id .. "/" .. label.id)
	fx("draws the override", dl and dl.content == "Hello", dl and dl.content)
	fx("second component linked too", two and two.type == "instance" and two.ref == active.id, two and two.type)
	fx("summary counts them", okR and table.find(rres.summary, "2 instances linked to their components") ~= nil, okR and rres.summary)
	fx("one undo step", lib.version == v1 + 1, lib.version)
	fx("component untouched", dump(chip) == before)
	-- an edit of the component reaches the instance; save and reopen keeps the link
	pcall(edit, lib, { { op = "set", id = chip.id, prop = "fill", value = "#16a34aff" } }, "Recolour")
	local dc = one and drawn(lib.doc, one.id)
	fx("component edit reaches it", dc and type(dc.fill) == "string" and dc.fill:lower() == "#16a34aff", dc and dump(dc.fill))
	local okB2, back2 = pcall(reopen, lib.doc)
	local one2 = okB2 and one and byId(back2, one.id)
	fx("reopened keeps the link", one2 and one2.type == "instance" and one2.ref == chip.id
		and one2.descendants and one2.descendants[label.id] and one2.descendants[label.id].content == "Hello", one2 and one2.type)
	local dl2 = one2 and drawn(back2, one.id .. "/" .. label.id)
	fx("reopened draws the override", dl2 and dl2.content == "Hello", dl2 and dl2.content)
	-- undo both steps: the import goes, the component is as it was
	Designs.undo(lib)
	Designs.undo(lib)
	fx("undo removes the linked instances", one and byId(lib.doc, one.id) == nil
		and dump(mains(lib.doc, "Chip")[1]) == before, #lib.doc.children)

	-- the component page imported again: two components with that key
	local okD, dres = import(KEYED, { destination = "page", did = lib.did, pages = { "Components" } })
	fx("components imported twice", okD and #mains(lib.doc, "Chip") == 2, okD and #mains(lib.doc, "Chip") or dres)
	local okA, ares = import(KEYED, { destination = "page", did = lib.did, pages = { "Screens" } })
	local aone = okA and made(lib.doc, ares.ids, "Chip one")
	fx("ambiguous duplicate stays a copy", aone and aone.type == "frame" and noted(ares, "component-ambiguous") == 2,
		aone and aone.type)
	local adl = aone and named(aone, "Label")
	fx("the copy still says Hello", adl and adl.content == "Hello", adl and adl.content)
end

-- the component deleted from the design: its instances stay copies, the other links
local okL2, l2 = import(KEYED, { destination = "new", name = "Library 2" })
local lib2 = okL2 and Designs.get(l2.did)
if lib2 then
	local chip = mains(lib2.doc, "Chip")[1]
	local okDel, del = pcall(edit, lib2, { { op = "delete", ids = { chip.id } } }, "Delete")
	fx("component deleted", okDel and #mains(lib2.doc, "Chip") == 0, del)
	local okR, rres = import(KEYED, { destination = "page", did = lib2.did, pages = { "Screens" } })
	local one, two = okR and made(lib2.doc, rres.ids, "Chip one"), okR and made(lib2.doc, rres.ids, "Chip two")
	fx("deleted component: copy", one and one.type == "frame" and noted(rres, "component-elsewhere") == 1, one and one.type)
	fx("other component still links", two and two.type == "instance", two and two.type)
end

-- the file changed: Chip has another layer, Chip two uses another variant
local okL3, l3 = import(KEYED, { destination = "new", name = "Library 3" })
local lib3 = okL3 and Designs.get(l3.did)
if lib3 then
	local okR, rres = import(KEYCHG, { destination = "page", did = lib3.did, pages = { "Screens" } })
	local one, two = okR and made(lib3.doc, rres.ids, "Chip one"), okR and made(lib3.doc, rres.ids, "Chip two")
	fx("changed component: copy", one and one.type == "frame" and noted(rres, "component-changed") == 1, one and one.type)
	fx("changed variant: copy", two and two.type == "frame" and noted(rres, "component-elsewhere") == 1, two and two.type)
	fx("changed copy draws its layers", one and #one.children == 3, one and #(one.children or {}))
end

-- without component keys nothing proves it is the same component
local okL4, l4 = import(UNKEYED, { destination = "new", name = "Library 4" })
local lib4 = okL4 and Designs.get(l4.did)
if lib4 then
	fx("no key, no identity", mains(lib4.doc, "Chip")[1].metadata.figmaKey == nil)
	local okR, rres = import(UNKEYED, { destination = "page", did = lib4.did, pages = { "Screens" } })
	local one = okR and made(lib4.doc, rres.ids, "Chip one")
	fx("unkeyed: copy", one and one.type == "frame" and noted(rres, "component-unproven") == 2, one and one.type)
	fx("unkeyed note in summary", okR and table.find(rres.summary, "Components from earlier imports link only with a Figma component key (2)") ~= nil,
		okR and rres.summary)
end

-- a component of the same name only: no link
local byName = Designs.create("Same name", { version = "1.0", children = {
	{ id = "chip", type = "frame", reusable = true, name = "Chip", x = 0, y = 0, width = 100, height = 32, children = {
		{ id = "lbl", type = "text", name = "Label", content = "Chip" } } },
} })
local okN, nres = import(KEYED, { destination = "page", did = byName.did, pages = { "Screens" } })
local none = okN and made(byName.doc, nres.ids, "Chip one")
fx("name alone never links", none and none.type == "frame" and noted(nres, "component-elsewhere") == 2, none and none.type)

-- a new design from the instances' page alone says why they are copies
local okP, pres = import(KEYED, { destination = "new", pages = { "Screens" } })
fx("page alone: copies noted", okP and noted(pres, "component-elsewhere") == 2, okP and pres.summary)

-- clipboard: the component pasted first, then a copy holding its instance
local clipDoc = Designs.create("Clip links", { version = "1.0", children = {} })
local okC1, c1 = call("fig_paste", { did = clipDoc.did, html = CLIPC })
local btn = okC1 and mains(clipDoc.doc, "Button")[1]
fx("pasted component keeps file key and id", btn and btn.metadata.figmaKey == "file:fixture:2:10", btn and btn.metadata.figmaKey or c1)
local okC2, c2 = call("fig_paste", { did = clipDoc.did, html = CLIP })
local cbuy = okC2 and made(clipDoc.doc, (function()
	local all = {}
	walk(clipDoc.doc.children, function(n)
		table.insert(all, n.id)
	end)
	return all
end)(), "Buy button")
fx("pasted instance links to the pasted component", cbuy and cbuy.type == "instance" and btn and cbuy.ref == btn.id,
	cbuy and (cbuy.ref or cbuy.type))
local cl = cbuy and btn and drawn(clipDoc.doc, cbuy.id .. "/" .. btn.children[1].id)
fx("pasted instance draws its override", cl and cl.content == "Buy now", cl and cl.content)
Designs.undo(clipDoc)
fx("undo the paste", named(clipDoc.doc, "Buy button") == nil and #mains(clipDoc.doc, "Button") == 1)

-- clipboard ids that must not link: the component pasted twice, the same
-- layer id from another file, file keys that disagree, no file key at all
local CLIPO, CLIPX, CLIPN = require("./fx/clip_other"), require("./fx/clip_conflict"), require("./fx/clip_nokey")
local function clipCase(name, first, second, code)
	local doc = Designs.create(name, { version = "1.0", children = {} })
	for _ = 1, first do
		call("fig_paste", { did = doc.did, html = CLIPC })
	end
	local ok, res = call("fig_paste", { did = doc.did, html = second })
	local b = named(doc.doc, "Buy button")
	fx(name .. ": no link", ok and b and b.type == "frame", b and (b.ref or b.type) or res)
	fx(name .. ": noted " .. code, noted(res, code) == 1, ok and dump(res.report and res.report.notes))
	return b
end
clipCase("component pasted twice", 2, CLIP, "component-ambiguous")
clipCase("same layer id, other file", 1, CLIPO, "component-unproven")
local xb = clipCase("file keys disagree", 1, CLIPX, "component-unproven")
fx("file keys disagree: no identity", xb and xb.metadata and xb.metadata.componentKey == nil, xb and xb.metadata and xb.metadata.componentKey)
clipCase("no file key", 1, CLIPN, "component-unproven")

-- component keys that conflict: one Figma layer id, two keys
local REKEYED = require("./fx/rekeyed_fig")
local okL5, l5 = import(KEYED, { destination = "new", name = "Library 5" })
local lib5 = okL5 and Designs.get(l5.did)
if lib5 then
	local okK = import(REKEYED, { destination = "page", did = lib5.did, pages = { "Components" } })
	local a, b = mains(lib5.doc, "Chip")[1], mains(lib5.doc, "Chip")[2]
	fx("two keys for one layer", okK and a and b and a.metadata.figma == b.metadata.figma
		and a.metadata.figmaKey ~= b.metadata.figmaKey, a and b and (a.metadata.figmaKey .. " " .. b.metadata.figmaKey))
	local function want(key)
		for _, m in mains(lib5.doc, "Chip") do
			if m.metadata.figmaKey == key then
				return m
			end
		end
	end
	local okR1, r1 = import(KEYED, { destination = "page", did = lib5.did, pages = { "Screens" } })
	local o1 = okR1 and made(lib5.doc, r1.ids, "Chip one")
	fx("the key decides (ck-chip)", o1 and o1.type == "instance" and o1.ref == want("key:ck-chip").id, o1 and (o1.ref or o1.type))
	local okR2, r2 = import(REKEYED, { destination = "page", did = lib5.did, pages = { "Screens" } })
	local o2 = okR2 and made(lib5.doc, r2.ids, "Chip one")
	fx("the key decides (ck-chip-2)", o2 and o2.type == "instance" and o2.ref == want("key:ck-chip-2").id, o2 and (o2.ref or o2.type))
end
local okL6, l6 = import(KEYED, { destination = "new", name = "Library 6" })
local lib6 = okL6 and Designs.get(l6.did)
if lib6 then
	local okR, rres = import(REKEYED, { destination = "page", did = lib6.did, pages = { "Screens" } })
	local one = okR and made(lib6.doc, rres.ids, "Chip one")
	fx("another key for the same layer: no link", one and one.type == "frame" and noted(rres, "component-unproven") == 1,
		one and (one.ref or one.type))
end
print(`fixture-only: {fixtureChecks} checks on component keys, clipboard file keys and font axes`)

-- ── a real file imported twice (with FIG_REAL_DIR): its component identity
-- comes from the file's own key; each import's instances keep its own component
local okRS, REALSW = pcall(function() return require("./fx/real_swaps") end)
if okRS then
	local okA, ra = import(REALSW, { destination = "new", name = "Prototype tests" })
	local rd = okA and Designs.get(ra.did)
	local first = rd and mains(rd.doc, "Card")[1]
	check("[real] identity from the file's own key", first and type(first.metadata.figmaKey) == "string"
		and first.metadata.figmaKey:find("^file:lk%-45215") ~= nil, first and first.metadata.figmaKey)
	local okB, rb = import(REALSW, { destination = "page", did = rd and rd.did or "" })
	local cards = rd and mains(rd.doc, "Card") or {}
	local newer
	for _, c in cards do
		newer = if c ~= first then c else newer
	end
	check("[real] imported twice: two components, one identity", #cards == 2 and newer
		and newer.metadata.figmaKey == first.metadata.figmaKey, #cards)
	local refs, wrong = 0, 0
	for _, id in (okB and rb.ids) or {} do
		walk({ byId(rd.doc, id) }, function(n)
			if n.type == "instance" then
				refs += 1
				wrong += if newer and n.ref == newer.id then 0 else 1
			end
		end)
	end
	check("[real] repeat import keeps its own component, never the earlier copy", refs == 3 and wrong == 0
		and noted(rb, "component-ambiguous") == 0, `{refs} instances, {wrong} elsewhere`)
	print("real repeat import: prototyping_swaps_and_instances.fig twice into one design")
else
	print("real repeat import: skipped (FIG_REAL_DIR not set)")
end

print(`service_test: {passed} passed, {failed} failed`)
if failed > 0 then
	error("service_test failed", 0)
end
