--!nocheck
-- Lane 21: Figma import. Native .fig files (raw fig-kiwi or the ZIP export
-- with images) and Figma's structured clipboard become editable layers.
--
-- Service calls (window and agents):
--   fig_scan   { base64, name? }          → { ticket, name, pages = {{index,id,name,layers}}, images }
--   fig_import { ticket, pages?, destination = "new"|"pages"|"page", did?, page?, at?, name? }
--                                         → { did, name, version, ids?, report, summary, images? }
--   fig_cancel { ticket }
--   fig_paste  { did, html?, svg?, picture?, into?, at?, page? }
--                                         → { kind = "figma"|"svg"|"picture", ids, version, summary }
--   fig_report { did }                    → the last import report kept for that design
-- Agent tool design_import_figma wraps scan + import.
local Codec = require("../fig_codec")
local Kiwi = require("../fig_kiwi")
local Convert = require("../fig_convert")
local Clip = require("../fig_clip")

local MAX_INPUT = 40 * 1048576
local MAX_DATA = 160 * 1048576
local KEEP = 15 * 60

local M = { id = "21-figma" }

local function bad(msg: string): never
	error("bad_params: " .. msg, 0)
end

local function clean(err: any): string
	local s = tostring(err)
	s = s:gsub("^bad_file: ", ""):gsub("^bad_params: ", "")
	return s
end

function M.install(env)
	local z, serve, emit, held, tell_changed = env.zeron, env.serve, env.emit, env.held, env.tell_changed
	local Designs = require("../designs")
	local Images = require("../images")
	local Edit = require("../edit")
	local Ops = require("../ops")
	local DesignFile = require("../design_file")
	local okPages, Pages = pcall(function() return require("../doc_pages") end)
	if not okPages or type(Pages) ~= "table" or type(Pages.ensure) ~= "function" then
		Pages = nil
	end
	local now = if type(z.test_clock) == "function" then z.test_clock else os.time

	local function yielder()
		local last = os.clock()
		return function()
			if os.clock() - last > 0.15 then
				z.sleep(0.001):await()
				last = os.clock()
			end
		end
	end

	-- ── parsing ──────────────────────────────────────────────────────────
	local scans = {} -- ticket → { at, ctx, zip, entries, images, name }
	local serial = 0
	local function sweep()
		local t = now()
		for k, s in scans do
			if t - s.at > KEEP then
				scans[k] = nil
			end
		end
	end

	-- base64 → bytes, refusing oversized input before decoding it
	local function fromBase64(b64: string, yield): string
		if #b64 > MAX_INPUT // 3 * 4 + 8 then
			bad(`Not a readable Figma file: files over {MAX_INPUT // 1048576} MB can't be opened here`)
		end
		return Codec.decode64(b64, yield)
	end

	-- bytes → scan record (no writes). Raises bad_file with a reason.
	local function parse(bytes: string, name: string?, yield)
		if #bytes > MAX_INPUT then
			error(`bad_file: files over {MAX_INPUT // 1048576} MB can't be opened here`, 0)
		end
		local zip, entries, canvas
		local images = {}
		if Codec.is_zip(bytes) then
			zip = bytes
			entries = Codec.zip_entries(bytes)
			local e = entries["canvas.fig"]
			if not e then
				error("bad_file: this ZIP has no canvas.fig (is it a Figma export?)", 0)
			end
			canvas = Codec.zip_read(bytes, e, yield, MAX_DATA)
			for path, entry in entries do
				local hex = path:match("^images/(%x+)$") or path:match("^images/(%x+)%.%w+$")
				if hex and entry.size > 0 then
					images[hex:lower()] = path
				end
			end
		else
			canvas = bytes
		end
		local r = Kiwi.read(canvas, Convert.WANT, yield, MAX_DATA)
		canvas = nil
		local ctx = Convert.prepare(r.message, yield)
		return { ctx = ctx, zip = zip, entries = entries, images = images, name = name, prelude = r.prelude, version = r.version }
	end

	local function scanResult(ticket, s)
		local n = 0
		for _ in s.images do
			n += 1
		end
		return { ticket = ticket, name = s.name, pages = Convert.pages(s.ctx), images = n,
			kind = if s.prelude == "fig-jam." then "figjam" else "design", version = s.version }
	end

	local function keep(s)
		sweep()
		serial += 1
		local ticket = `fig{now()}-{serial}`
		s.at = now()
		scans[ticket] = s
		return ticket
	end

	serve("fig_scan", function(args)
		if type(args.base64) ~= "string" or args.base64 == "" then
			bad("fig_scan needs base64 file data")
		end
		local yield = yielder()
		local bytes = fromBase64(args.base64, yield)
		args.base64 = nil
		local ok, s = pcall(parse, bytes, type(args.name) == "string" and args.name or nil, yield)
		if not ok then
			bad("Not a readable Figma file: " .. clean(s))
		end
		local ticket = keep(s)
		return scanResult(ticket, s)
	end, true)

	serve("fig_cancel", function(args)
		if type(args.ticket) == "string" then
			scans[args.ticket] = nil
		end
		return { ok = true }
	end, true)

	-- ── pictures ─────────────────────────────────────────────────────────
	-- Stores the pictures the chosen pages use; url → key.
	local function pictures(s, report, yield)
		local keys = {}
		local unreadable = 0
		for _, img in report.images do
			local path = s.images[img.hash]
			if path and s.zip then
				local ok, res = pcall(function()
					local data = Codec.zip_read(s.zip, s.entries[path], yield, 64 * 1048576)
					return Images.put(Codec.encode64(data, yield))
				end)
				if ok and res and res.key then
					keys[img.url] = res.key
				else
					img.missing = true
					unreadable += 1
				end
			end
			yield()
		end
		if unreadable > 0 then
			table.insert(report.notes, { code = "images-unreadable", count = unreadable, ids = {},
				message = "Pictures in the file that can't be read are left out" })
		end
		return keys
	end

	-- ── conversion ───────────────────────────────────────────────────────
	-- design file → Vu roots per page, tokens merged. One import for every
	-- page, so an instance can name a component on another page; each the file format
	-- root gives one Vu root, in order, which splits them back by page.
	local function toVu(doc)
		local all, pages = {}, {}
		for _, page in doc.children do
			local ids = {}
			for _, c in page.children do
				table.insert(all, c)
			end
			table.insert(pages, { id = page.id, name = page.name, roots = ids, n = #page.children })
		end
		local design, w = DesignFile.fromDesignFile({ version = doc.version, variables = doc.variables, children = all }, {})
		if not design then
			error("bad_file: " .. tostring(w and w[1] or "conversion failed"), 0)
		end
		local roots = design.children or {}
		if #roots ~= #all then
			error(`bad_file: {#all} layers became {#roots}`, 0)
		end
		local k = 0
		for _, p in pages do
			for _ = 1, p.n do
				k += 1
				table.insert(p.roots, roots[k].id)
			end
			p.n = nil
		end
		local warnings = {}
		for _, msg in w or {} do
			if not table.find(warnings, msg) then
				table.insert(warnings, msg)
			end
		end
		return roots, pages, design.tokens or {}, warnings
	end

	local function bounds(list)
		local x0, x1, y0 = math.huge, -math.huge, math.huge
		for _, r in list do
			local x, y = tonumber(r.x) or 0, tonumber(r.y) or 0
			local w = tonumber(r.width) or (type(r.width) == "string" and tonumber(r.width:match("%(([%d%.]+)%)"))) or 0
			x0, y0 = math.min(x0, x), math.min(y0, y)
			x1 = math.max(x1, x + w)
		end
		if x0 == math.huge then
			return nil
		end
		return { x0 = x0, x1 = x1, y0 = y0 }
	end

	-- Without the page model in this build, pages sit side by side.
	local function spread(roots, pages)
		local byId = {}
		for _, r in roots do
			byId[r.id] = r
		end
		local cursor
		for _, p in pages do
			local list = {}
			for _, id in p.roots do
				table.insert(list, byId[id])
			end
			local b = bounds(list)
			if b then
				if cursor then
					local dx = cursor - b.x0
					for _, r in list do
						r.x = (tonumber(r.x) or 0) + dx
					end
					cursor += b.x1 - b.x0 + 400
				else
					cursor = b.x1 + 400
				end
			end
		end
	end

	local function remember(did, report, source)
		pcall(Designs.kv_set, "figreport:" .. did, {
			at = os.time(), source = source, summary = Convert.summary(report), pages = report.pages,
			unresolved = report.unresolved, notes = report.notes, images = report.images, fonts = report.fonts,
			layers = report.layers,
		})
	end

	local adopt
	local function newDesign(s, chosen, name, yield)
		local doc, report = Convert.convert(s.ctx, chosen, { yield = yield, link = true, images = (function()
			local m = {}
			for hex in s.images do
				m[hex] = "images/" .. hex .. ".png"
			end
			return m
		end)() })
		if #doc.children == 0 then
			bad("Choose at least one page")
		end
		local keys = pictures(s, report, yield)
		adopt(nil, report, nil, nil)
		local roots, pages, tokens, warnings = toVu(doc)
		local design = { version = "1.0", children = roots }
		if next(tokens) then
			design.tokens = tokens
		end
		if Pages and #pages > 0 then
			design.pages = {}
			local of = {}
			for _, p in pages do
				table.insert(design.pages, { id = p.id, name = p.name })
				for _, id in p.roots do
					of[id] = p.id
				end
			end
			for _, r in roots do
				r.page = of[r.id]
			end
			pcall(Pages.normalize, design)
		elseif #pages > 1 then
			spread(roots, pages)
		end
		local d = Designs.create(name or s.name or "Figma import", design)
		local ok, res = pcall(function()
			for url, key in keys do
				Images.link(d.did, url, key)
			end
			local missing = Images.missing(d.doc, Images.links(d.did))
			remember(d.did, report, s.name)
			return missing
		end)
		if not ok then
			Designs.delete(d.did)
			error(res, 0)
		end
		emit("designs", {})
		local summary = Convert.summary(report)
		for _, w in warnings do
			table.insert(summary, w)
		end
		return { did = d.did, name = d.name, version = d.version, report = report, summary = summary,
			images = if #res > 0 then res else nil, warnings = summary }
	end

	-- The paste op gives every node a new id. Instances that came in with
	-- their component are pointed at its new id, their overrides at its new
	-- layer ids (old and new trees walked side by side).
	local function relink(draft, roots, made)
		local map = {}
		local function pair(a, b)
			if type(a) ~= "table" or type(b) ~= "table" then
				return
			end
			if type(a.id) == "string" and type(b.id) == "string" then
				map[a.id] = b.id
			end
			if type(a.children) == "table" and type(b.children) == "table" then
				for i, c in a.children do
					pair(c, b.children[i])
				end
			end
		end
		local placed = {}
		for i, r in roots do
			local f = made[i] and draft:find(made[i])
			if f then
				pair(r, f.node)
				table.insert(placed, f.node)
			end
		end
		local linked = 0
		local function fix(n)
			if n.type == "instance" and type(n.ref) == "string" and map[n.ref] then
				n.ref = map[n.ref]
				if type(n.descendants) == "table" then
					local moved = {}
					for k, v in n.descendants do
						local parts = {}
						for seg in string.gmatch(k, "[^/]+") do
							table.insert(parts, map[seg] or seg)
						end
						moved[table.concat(parts, "/")] = v
					end
					n.descendants = moved
				end
				linked += 1
			end
			for _, c in n.children or {} do
				fix(c)
			end
		end
		for _, n in placed do
			fix(n)
		end
		return map
	end

	-- ── components from earlier imports ──────────────────────────────────
	-- An instance whose component didn't come along links to one already in
	-- the design only when its lasting Figma identity names exactly one, and
	-- every layer lines up by Figma id. Names alone never link.
	local function components(doc)
		local byKey, byFigma = {}, {}
		local function walk(list)
			for _, n in list or {} do
				local m = type(n) == "table" and n.reusable == true and type(n.metadata) == "table" and n.metadata
				if m and m.figmaKey then
					byKey[m.figmaKey] = byKey[m.figmaKey] or {}
					table.insert(byKey[m.figmaKey], n)
				end
				if m and m.figma then
					byFigma[m.figma] = true
				end
				walk(type(n) == "table" and n.children)
			end
		end
		walk(doc and doc.children)
		return { byKey = byKey, byFigma = byFigma }
	end

	local SKIP = { id = true, children = true, metadata = true, reusable = true, type = true, page = true, ref = true,
		descendants = true }
	local ROOT = { x = true, y = true, rotation = true, name = true }
	local function vdiff(a, b, root)
		if a.type ~= b.type then
			return nil
		end
		local d = {}
		for k, v in a do
			if not SKIP[k] and k:sub(1, 2) ~= "__" and not Convert.same(v, b[k]) then
				d[k] = Convert.deep(v)
			end
		end
		for k in b do
			if not SKIP[k] and k:sub(1, 2) ~= "__" and a[k] == nil and not (root and ROOT[k]) then
				return nil
			end
		end
		return d
	end
	local function layer(n)
		local f = type(n.metadata) == "table" and n.metadata.figma
		return type(f) == "string" and f:match("([^;]+)$") or nil
	end
	local function lines(a, b, into)
		local x, y = a.children or {}, b.children or {}
		if #x ~= #y then
			return false
		end
		for i, c in x do
			local m = y[i]
			local d = layer(c) ~= nil and layer(c) == layer(m) and vdiff(c, m, false)
			if not d or not lines(c, m, into) then
				return false
			end
			if next(d) then
				into[m.id] = d
			end
		end
		return true
	end

	function adopt(draft, report, dest, map)
		local linked = 0
		for _, s in report.seek or {} do
			local f = map and map[s.id] and draft:find(map[s.id])
			if map and not f then
				continue -- inside an instance linked above
			end
			local list = dest and s.key and dest.byKey[s.key]
			if f and list and #list == 1 then
				local main, desc = list[1], {}
				local inst = vdiff(f.node, main, true)
				if inst and lines(f.node, main, desc) then
					local n = f.node
					inst.id, inst.type, inst.ref = n.id, "instance", main.id
					inst.x, inst.y, inst.name, inst.page, inst.metadata = n.x, n.y, n.name, n.page, n.metadata
					inst.descendants = if next(desc) then desc else nil
					f.list[f.index] = inst
					draft.index = nil
					linked += 1
				else
					Convert.note(report, "component-changed", "Instances whose component in the design has other layers stay copies", s.component)
				end
			elseif f and list then
				Convert.note(report, "component-ambiguous", "Instances whose component is in the design more than once stay copies", s.component)
			elseif dest and dest.byFigma[s.component] then
				Convert.note(report, "component-unproven", "Components from earlier imports link only with a Figma component key", s.component)
			else
				Convert.note(report, "component-elsewhere", "Instances whose component isn't imported stay copies", s.component)
			end
		end
		report.linked = (report.linked or 0) + linked
	end

	-- Inserts converted pages into an open design as one undo step.
	local function into(d, doc, report, keys, opts)
		local roots, pages, tokens, warnings = toVu(doc)
		if #roots == 0 then
			bad("Nothing to paste: the selection has no visible layers")
		end
		local asPages = opts.destination == "pages" and Pages ~= nil
		if opts.destination == "pages" and not Pages then
			spread(roots, pages)
		end
		local boxes = {}
		for i, r in roots do
			boxes[i] = { tonumber(r.x) or 0, tonumber(r.y) or 0 }
		end
		local op = { op = "paste", into = opts.into, clip = { zeronDesignClip = 1, source = "figma", nodes = roots,
			detached = roots, boxes = boxes, tokens = tokens } }
		if type(opts.at) == "table" and tonumber(opts.at.x) and tonumber(opts.at.y) then
			op.at = { x = tonumber(opts.at.x), y = tonumber(opts.at.y) }
		elseif not asPages and not opts.into then
			-- beside what is already there, keeping the pasted layers' arrangement
			local existing = bounds(d.doc.children or {})
			local mine = bounds(roots)
			if existing and mine then
				op.at = { x = existing.x1 + 200 + (boxes[1][1] - mine.x0), y = existing.y0 + (boxes[1][2] - mine.y0) }
			end
		end
		local dest = components(d.doc)
		local draft = Edit.draft(d)
		local ok, made = pcall(Ops.run, draft, { op })
		if ok then
			ok, made = pcall(function()
				adopt(draft, report, dest, relink(draft, roots, made))
				return made
			end)
		end
		if not ok then
			Designs.rollback(d)
			bad(if type(made) == "table" and made.draft_error then made.draft_error else clean(made))
		end
		if Pages and not opts.into then
			local okp, perr = pcall(function()
				local doc2 = draft.d.doc
				Pages.ensure(doc2)
				local target = opts.page
				if asPages then
					local start = 1
					for _, p in pages do
						local entry = Pages.add(doc2, p.name)
						local mine = {}
						for k = start, start + #p.roots - 1 do
							table.insert(mine, made[k])
						end
						start += #p.roots
						if #mine > 0 then
							Pages.assign(doc2, mine, entry.id)
						end
					end
				elseif type(target) == "string" and Pages.get(doc2, target) then
					Pages.assign(doc2, made, target)
				end
				Pages.normalize(doc2)
			end)
			if not okp then
				table.insert(warnings, "Pages: " .. clean(perr))
			end
		end
		draft:finish()
		-- pictures are linked once the layers are in, so a failed import leaves the design as it was
		for url, key in keys do
			Images.link(d.did, url, key)
		end
		local label = opts.label or "Import from Figma"
		local c = Designs.commit(d, label, "person", nil)
		tell_changed(d, c, "person", label, nil, nil, made)
		local summary = Convert.summary(report)
		for _, w in warnings do
			table.insert(summary, w)
		end
		return { did = d.did, version = d.version, ids = made, report = report, summary = summary }
	end

	local function importScan(args, s)
		local chosen = nil
		if type(args.pages) == "table" then
			chosen = {}
			for _, v in args.pages do
				local i = tonumber(v)
				if i and s.ctx.pages[i] then
					table.insert(chosen, i)
				else
					for k, p in Convert.pages(s.ctx) do
						if p.id == v or p.name == v then
							table.insert(chosen, k)
						end
					end
				end
			end
			if #chosen == 0 then
				bad("Choose at least one page")
			end
		end
		local yield = yielder()
		local dest = args.destination or "new"
		if dest == "new" then
			return newDesign(s, chosen, type(args.name) == "string" and args.name ~= "" and args.name or nil, yield)
		end
		if dest ~= "pages" and dest ~= "page" then
			bad("destination is new, pages or page")
		end
		if type(args.did) ~= "string" then
			bad("Open a design to import into")
		end
		local d = held(args.did)
		local imageMap = {}
		for hex in s.images do
			imageMap[hex] = "images/" .. hex .. ".png"
		end
		local doc, report = Convert.convert(s.ctx, chosen, { yield = yield, link = true, images = imageMap })
		local keys = pictures(s, report, yield)
		local res = into(d, doc, report, keys, { destination = dest, page = args.page, at = args.at })
		pcall(Designs.kv_set, "figreport:" .. d.did, nil)
		remember(d.did, report, s.name)
		local missing = Images.missing(d.doc, Images.links(d.did))
		res.images = if #missing > 0 then missing else nil
		return res
	end

	serve("fig_import", function(args)
		local s = type(args.ticket) == "string" and scans[args.ticket]
		if not s then
			bad("This Figma file is no longer open. Choose it again.")
		end
		local res = importScan(args, s)
		scans[args.ticket] = nil
		return res
	end)

	-- ── clipboard ────────────────────────────────────────────────────────
	local function paste(args)
		if type(args.did) ~= "string" then
			bad("Open a design to paste into")
		end
		local d = held(args.did)
		local yield = yielder()
		local opts = { destination = "page", page = args.page, at = args.at, into = args.into }
		if type(args.html) == "string" and Clip.is_figma(args.html) then
			local buf = Clip.buffer(args.html, yield)
			if not buf then
				bad("The Figma clipboard data is unreadable. Copy the layers again.")
			end
			local ok, s = pcall(parse, buf, nil, yield)
			if not ok then
				bad("The Figma clipboard data is unreadable: " .. clean(s))
			end
			local all = {}
			for i in s.ctx.pages do
				table.insert(all, i)
			end
			local meta = Clip.meta(args.html)
			local doc, report = Convert.convert(s.ctx, all, { yield = yield, link = true, clipboard = true,
				fileKey = type(meta) == "table" and type(meta.fileKey) == "string" and meta.fileKey ~= "" and meta.fileKey or nil })
			opts.label = "Paste from Figma"
			local res = into(d, doc, report, {}, opts)
			res.kind = "figma"
			if #report.images > 0 then
				table.insert(res.summary, "Figma leaves pictures out of copies. Link them from Assets.")
			end
			local missing = Images.missing(d.doc, Images.links(d.did))
			res.images = if #missing > 0 then missing else nil
			return res
		end
		if type(args.svg) == "string" and args.svg:find("<svg", 1, true) then
			local design, warnings = require("../svg").fromSvg(args.svg)
			if not design or not design.children or #design.children == 0 then
				bad(warnings and warnings[1] or "The SVG on the clipboard has no shapes")
			end
			local roots = design.children
			local boxes = {}
			for i, r in roots do
				boxes[i] = { tonumber(r.x) or 0, tonumber(r.y) or 0 }
			end
			local op = { op = "paste", into = args.into, clip = { zeronDesignClip = 1, source = "svg", nodes = roots,
				detached = roots, boxes = boxes, tokens = design.tokens or {} } }
			if type(args.at) == "table" then
				op.at = { x = tonumber(args.at.x) or 0, y = tonumber(args.at.y) or 0 }
			end
			local draft = Edit.draft(d)
			local ok, made = pcall(Ops.run, draft, { op })
			if not ok then
				Designs.rollback(d)
				bad(if type(made) == "table" and made.draft_error then made.draft_error else clean(made))
			end
			if Pages and type(args.page) == "string" then
				pcall(function()
					Pages.ensure(draft.d.doc)
					Pages.assign(draft.d.doc, made, args.page)
				end)
			end
			draft:finish()
			local c = Designs.commit(d, "Paste as SVG", "person", nil)
			tell_changed(d, c, "person", "Paste as SVG", nil, nil, made)
			return { kind = "svg", did = d.did, version = d.version, ids = made, summary = { "Pasted as SVG layers" } }
		end
		if type(args.picture) == "string" and args.picture ~= "" then
			local img = Images.put(args.picture)
			local url = "media:" .. img.key
			Images.link(d.did, url, img.key)
			local w, h = img.w or 200, img.h or 200
			local root = { id = "picture", type = "frame", name = "Pasted picture", x = 0, y = 0, width = w, height = h,
				fill = { type = "image", url = url, mode = "cover" } }
			local op = { op = "paste", into = args.into, clip = { zeronDesignClip = 1, source = "picture",
				nodes = { root }, detached = { root }, boxes = { { 0, 0 } }, tokens = {} } }
			if type(args.at) == "table" then
				op.at = { x = tonumber(args.at.x) or 0, y = tonumber(args.at.y) or 0 }
			end
			local draft = Edit.draft(d)
			local ok, made = pcall(Ops.run, draft, { op })
			if not ok then
				Designs.rollback(d)
				bad(if type(made) == "table" and made.draft_error then made.draft_error else clean(made))
			end
			if Pages and type(args.page) == "string" then
				pcall(function()
					Pages.ensure(draft.d.doc)
					Pages.assign(draft.d.doc, made, args.page)
				end)
			end
			draft:finish()
			local c = Designs.commit(d, "Paste picture", "person", nil)
			tell_changed(d, c, "person", "Paste picture", nil, nil, made)
			return { kind = "picture", did = d.did, version = d.version, ids = made, summary = { "Pasted as a picture" } }
		end
		return bad("The clipboard has no Figma layers, SVG or picture")
	end
	serve("fig_paste", paste)

	serve("fig_report", function(args)
		if type(args.did) ~= "string" then
			bad("fig_report needs did")
		end
		return { report = Designs.kv_get("figreport:" .. args.did) }
	end, true)

	-- ── agents ───────────────────────────────────────────────────────────
	z.tool({ name = "design_import_figma", run = function(args)
		if type(args.html) == "string" then
			if type(args.did) ~= "string" then
				bad("Pass did to paste Figma clipboard HTML into a design")
			end
			return env.exclusive(args.did, paste, { did = args.did, html = args.html, page = args.page })
		end
		if type(args.base64) ~= "string" then
			bad("Pass base64 of a .fig file (or html of a Figma clipboard with did)")
		end
		local yield = yielder()
		local ok, s = pcall(parse, fromBase64(args.base64, yield), args.name, yield)
		if not ok then
			bad("Not a readable Figma file: " .. clean(s))
		end
		if args.list == true then
			local ticket = keep(s)
			return scanResult(ticket, s)
		end
		local call = { pages = args.pages, destination = args.destination or (if args.did then "pages" else "new"),
			did = args.did, page = args.page, name = args.name }
		local res
		if call.destination ~= "new" and type(call.did) == "string" then
			res = env.exclusive(call.did, importScan, call, s)
		else
			res = importScan(call, s)
		end
		return { did = res.did, name = res.name, version = res.version, ids = res.ids, summary = res.summary,
			unresolvedComponents = res.report and res.report.unresolved, missingImages = res.images }
	end })
end

return M
