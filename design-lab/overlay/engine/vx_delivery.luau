--!nonstrict
-- Vector export in the service (lane 22): frames of a held design to SVG
-- documents or a multi-page PDF. Two ways in:
--
--   Headless (lane 25's design_export, CLI):  Delivery.export(args)
--     args = { did, ids?, scope?, page?, format = "svg" | "pdf", outline = true, title?, labels?, partial = false }
--     -> { files = { { name, mime, text? | base64? } }, warnings, partial } or { error }
--     Raster pieces need a window to draw them: without one the export fails and
--     names them, unless `partial = true` (then they're left out and listed).
--
--   The editor window (tab/vx_export.luau), through service calls installed
--   by engine/ext/p22_export.luau: vx_export, vx_piece, vx_finish, vx_part.
--
-- Delivery.bind(env) is called once by the service extension.

local Scene = require("./vx_scene")
local Svg = require("./vx_svg")
local Pdf = require("./vx_pdf")
local List = require("./vx_list")
local Fonts = require("./vx_fonts")
local Font = require("./vx_font")
local Png = require("./vx_png")

local M = {}
local env: any = nil
M.PART = 768 * 1024        -- bytes of PDF a part carries to the window
M.HEADLESS_MAX = 8 * 1024 * 1024
M.JOB_TTL = 300

function M.bind(e: any)
	env = e
end

local function zeron(): any
	return env and env.zeron
end

-- Pictures by `img:<key>`: mime, base64, w, h (a service call: awaits).
local function image_reader(): (string) -> (string?, string?, number?, number?)
	local cache = {}
	local ok_i, Images = pcall(function() return require("./images") end)
	return function(src: string)
		if cache[src] ~= nil then
			local c = cache[src]
			if c == false then
				return nil
			end
			return c.mime, c.base64, c.w, c.h
		end
		local key = string.match(src or "", "^img:(.+)$")
		local got = nil
		if key and ok_i and Images and Images.get then
			local ok, r = pcall(Images.get, key)
			if ok and type(r) == "table" and r.base64 then
				local w, h = r.w, r.h
				if (not w or w == 0) and Images.sniff and Images.decode64 then
					local _, sw, sh = Images.sniff(Images.decode64(string.sub(tostring(r.base64), 1, 64)) or "")
					w, h = sw, sh
				end
				got = { mime = r.mime, base64 = r.base64, w = w, h = h }
			end
		end
		cache[src] = got or false
		if not got then
			return nil
		end
		return got.mime, got.base64, got.w, got.h
	end
end

local function measure_fn(): any
	local z = zeron()
	if z and type(z.measure_text) == "function" then
		return function(s: string, o: any): number
			local w = z.measure_text(s, o)
			return w
		end
	end
	return nil
end

-- Frames of the request, with document fonts registered.
function M.frames(args: any): ({ any }?, any)
	if type(args) ~= "table" or type(args.did) ~= "string" then
		return nil, "bad_params: did is required"
	end
	local held = env and env.held
	if not held then
		return nil, "the export service isn't installed"
	end
	local okh, d = pcall(held, args.did)
	if not okh or type(d) ~= "table" then
		return nil, "Design not found"
	end
	-- (this export's own fonts: never another document's, even when exports interleave)
	local fonts = Fonts.for_document(d.did, d.doc)
	local images = nil
	local okl, Library = pcall(function() return require("./library") end)
	if okl and Library and Library.bind then
		local ok, links = pcall(Library.bind, d)
		images = if ok then links else nil
	end
	local icons = nil
	local oka, Agent = pcall(function() return require("./agent") end)
	if oka and Agent then
		icons = Agent.icons
	end
	local current = args.page
	if current == nil and args.scope == "page" then
		local okv, view = pcall(function()
			local Designs = require("./designs")
			return Designs.kv_get("pageview:" .. d.did)
		end)
		if okv and type(view) == "table" then
			current = view.current
		end
	end
	local ok, frames = pcall(Scene.frames, d.doc, {
		ids = args.ids, scope = args.scope, page = args.page, current_page = current,
		theme = d.view_theme, images = images, icons = icons,
		prepare = function(roots: any)
			local oki, Icons = pcall(function() return require("./icons") end)
			if oki and Icons and Icons.need and Icons.used then
				pcall(function()
					Icons.need(Icons.used(roots))
				end)
			end
		end,
	})
	if not ok then
		return nil, tostring(frames)
	end
	for _, f in frames do
		f.fonts = fonts
	end
	return frames, d
end

local function warnings_of(reports: { any }): { string }
	local out, seen = {}, {}
	for _, r in reports do
		for _, w in r.order or {} do
			if not seen[w] then
				seen[w] = true
				table.insert(out, w)
			end
		end
	end
	return out
end

-- SVG files (one a frame) with their raster slots.
function M.svg_files(frames: { any }, args: any): ({ any }, { string })
	local image = image_reader()
	local measure = measure_fn()
	local files, reports = {}, {}
	local mesh = List.mesh_budget(args) -- (one for the whole export)
	for _, f in frames do
		local svg, report = Svg.document(f, {
			fonts = f.fonts or Fonts, measure = measure, outline = args.outline ~= false, slots = args.slots ~= false, mesh = mesh,
			image = function(src: string)
				local mime, b64 = image(src)
				return mime, b64
			end,
		})
		table.insert(reports, report)
		local slots = {}
		for _, s in report.slots do
			table.insert(slots, { slot = s.slot, id = s.id, fx = f.x or 0, fy = f.y or 0, x = s.x, y = s.y, w = s.w, h = s.h, pad = s.pad, why = s.why, ids = s.ids, fxl = s.fxl, mode = s.mode })
		end
		table.insert(files, { id = f.id, name = f.name, page = f.page, page_name = f.page_name, file = f.file, path = f.path,
			w = f.w, h = f.h, svg = svg, slots = slots, dropped = report.dropped })
	end
	return files, warnings_of(reports)
end

-- PDF page descriptions (kept in the service: they hold parsed faces).
function M.pdf_pages(frames: { any }, args: any): ({ any }, { string })
	local image = image_reader()
	local measure = measure_fn()
	local pages, reports = {}, {}
	local mesh = List.mesh_budget(args) -- (one for the whole export)
	for _, f in frames do
		local page = Pdf.page(f, { fonts = f.fonts or Fonts, measure = measure, slots = args.slots ~= false, image = image, effect_pieces = args.window == true, mesh = mesh })
		table.insert(pages, page)
		table.insert(reports, page.report)
	end
	return pages, warnings_of(reports)
end

-- The PDF bytes as parts (strings), pieces[page][slot] filled where drawn.
function M.write_pdf(pages: { any }, pieces: any, args: any): { string }
	local parts = {}
	local buf, size = {}, 0
	local writer = Pdf.new(function(data: string)
		table.insert(buf, data)
		size += #data
		if size >= M.PART then
			table.insert(parts, table.concat(buf))
			table.clear(buf)
			size = 0
		end
		return nil
	end)
	for i, page in pages do
		writer:add(page, pieces and pieces[i] or nil)
	end
	writer:finish({ title = args.title or (pages[1] and pages[1].name) or "Export", bookmarks = args.bookmarks ~= false,
		labels = args.labels, date = os.date("!%Y%m%d%H%M%SZ") })
	if #buf > 0 then
		table.insert(parts, table.concat(buf))
	end
	return parts
end

local function slots_of(pages: { any }): { any }
	local out = {}
	for pi, page in pages do
		for _, s in page.slots or {} do
			table.insert(out, { key = `{pi}:{s.slot}`, page = pi, slot = s.slot, id = s.id, frame = page.id, fx = page.x or 0, fy = page.y or 0, x = s.x, y = s.y, w = s.w, h = s.h, pad = s.pad, why = s.why, ids = s.ids, fxl = s.fxl, mode = s.mode })
		end
	end
	return out
end

-- (headless: no piece is drawn, so "embedded as pixels" never holds)
local function unembedded(warnings: { string }): { string }
	local out = {}
	for _, w in warnings do
		if string.sub(w, 1, 19) ~= "Embedded as pixels:" then
			table.insert(out, w)
		end
	end
	return out
end

-- Headless export (no window): vector only.
function M.export(args: any): any
	local ok, res = pcall(function(): any
		local frames, d = M.frames(args)
		if not frames then
			return { error = tostring(d) }
		end
		local format = args.format or "svg"
		local partial = args.partial == true
		if format == "svg" then
			local files, warnings = M.svg_files(frames, { outline = args.outline, slots = true })
			local out, missing = {}, {}
			for _, f in files do
				for _, s in f.slots do
					table.insert(missing, `{f.name}: {s.why}`)
				end
				-- (what the writer couldn't draw counts as missing: never dropped silently)
				for _, why in f.dropped or {} do
					table.insert(missing, `{f.name}: {why}`)
				end
				table.insert(out, { name = (if #files > 1 then f.path else f.file) .. ".svg", mime = "image/svg+xml", text = f.svg, id = f.id, page = f.page })
			end
			if #missing > 0 and not partial then
				return { error = `Needs the editor window to draw {#missing} raster piece(s): {table.concat(missing, "; ")}. Export from the editor, or pass partial = true to leave them out.` }
			end
			warnings = unembedded(warnings)
			if #missing > 0 then
				table.insert(warnings, `Left out (no window to draw them): {table.concat(missing, "; ")}`)
			end
			return { files = out, warnings = warnings, partial = #missing > 0 }
		elseif format == "pdf" then
			local pages, warnings = M.pdf_pages(frames, { slots = true })
			local missing = slots_of(pages)
			if #missing > 0 and not partial then
				local names = {}
				for _, s in missing do
					table.insert(names, `{pages[s.page].name}: {s.why}`)
				end
				return { error = `Needs the editor window to draw {#missing} raster piece(s): {table.concat(names, "; ")}. Export from the editor, or pass partial = true to leave them out.` }
			end
			warnings = unembedded(warnings)
			if #missing > 0 then
				local names = {}
				for _, s in missing do
					table.insert(names, `{pages[s.page].name}: {s.why}`)
				end
				table.insert(warnings, `Left out (no window to draw them): {table.concat(names, "; ")}`)
			end
			local parts = M.write_pdf(pages, nil, args)
			local bytes = table.concat(parts)
			if #bytes > M.HEADLESS_MAX then
				return { error = `The PDF is {math.ceil(#bytes / 1048576)} MiB; agents get at most 8 MiB. Export fewer frames or use the editor.` }
			end
			local name = Scene.safe_name(args.title or (if #frames == 1 then frames[1].name else "Export")) .. ".pdf"
			return { files = { { name = name, mime = "application/pdf", base64 = Font.base64(bytes) } }, warnings = warnings, partial = #missing > 0, pages = #pages }
		end
		return { error = `bad_params: format is svg or pdf, not "{tostring(format)}"` }
	end)
	if not ok then
		local msg = tostring(res)
		return { error = (string.gsub(msg, "^bad_params: ", "")) }
	end
	return res
end

-- Window jobs (PDF): ticket -> { pages, pieces, parts, at }.
local jobs: { [string]: any } = {}
local serial = 0
local function sweep()
	local now = os.time()
	for k, j in jobs do
		if now - j.at > M.JOB_TTL then
			jobs[k] = nil
		end
	end
end

function M.start(args: any): any
	sweep()
	local frames, d = M.frames(args)
	if not frames then
		error(tostring(d), 0)
	end
	local format = args.format or "pdf"
	if format == "list" then
		-- (the frames a raster export covers, named as the vector files are)
		local list = {}
		for _, f in frames do
			table.insert(list, { id = f.id, name = f.name, file = f.file, path = f.path, page = f.page, page_name = f.page_name, w = f.w, h = f.h })
		end
		return { format = "list", frames = list }
	elseif format == "svg" then
		local files, warnings = M.svg_files(frames, { outline = args.outline, slots = true })
		return { format = "svg", files = files, warnings = warnings }
	end
	local pages, warnings = M.pdf_pages(frames, { slots = true, window = true })
	serial += 1
	local ticket = `vx{serial}-{os.time()}`
	jobs[ticket] = { pages = pages, pieces = {}, at = os.time(), args = args }
	local info = {}
	for _, p in pages do
		table.insert(info, { id = p.id, name = p.name, page = p.page, page_name = p.page_name, w = p.w, h = p.h })
	end
	return { format = "pdf", ticket = ticket, slots = slots_of(pages), pages = info, warnings = warnings }
end

-- One raster piece: { ticket, key = "page:slot", png = base64 } or { jpeg, w, h }.
function M.piece(args: any): any
	local job = jobs[args.ticket or ""]
	if not job then
		error("bad_params: that export expired; start it again", 0)
	end
	job.at = os.time()
	local pi, slot = string.match(args.key or "", "^(%d+):(%d+)$")
	if not pi then
		error("bad_params: bad piece key", 0)
	end
	local entry
	if type(args.jpeg) == "string" then
		entry = { jpeg = args.jpeg, w = args.w, h = args.h }
	elseif type(args.png) == "string" then
		local z = zeron()
		local planes, err = Png.planes(Font.unbase64(args.png), function()
			if z and z.sleep then
				z.sleep(0):await()
			end
		end)
		if not planes then
			error("bad_params: " .. tostring(err), 0)
		end
		entry = planes
	else
		error("bad_params: a piece needs png or jpeg", 0)
	end
	local n = tonumber(pi) :: number
	job.pieces[n] = job.pieces[n] or {}
	job.pieces[n][tonumber(slot) :: number] = entry
	return { ok = true }
end

function M.finish(args: any): any
	local job = jobs[args.ticket or ""]
	if not job then
		error("bad_params: that export expired; start it again", 0)
	end
	job.at = os.time()
	local missing = {}
	for _, s in slots_of(job.pages) do
		if not (job.pieces[s.page] and job.pieces[s.page][s.slot]) then
			table.insert(missing, s)
		end
	end
	if #missing > 0 and args.partial ~= true then
		local names = {}
		for _, s in missing do
			table.insert(names, `{job.pages[s.page].name}: {s.why}`)
		end
		error(`{#missing} raster piece(s) weren't drawn: {table.concat(names, "; ")}`, 0)
	end
	local opts = table.clone(job.args)
	opts.title = args.title or opts.title
	opts.labels = args.labels or opts.labels
	if args.bookmarks ~= nil then
		opts.bookmarks = args.bookmarks
	end
	job.parts = M.write_pdf(job.pages, job.pieces, opts)
	job.pages = nil
	job.pieces = nil
	local bytes = 0
	for _, p in job.parts do
		bytes += #p
	end
	return { parts = #job.parts, bytes = bytes, missing = #missing }
end

function M.part(args: any): any
	local job = jobs[args.ticket or ""]
	if not job or not job.parts then
		error("bad_params: that export expired; start it again", 0)
	end
	job.at = os.time()
	local i = tonumber(args.i) or 1
	local p = job.parts[i]
	if not p then
		error("bad_params: no such part", 0)
	end
	if i >= #job.parts then
		jobs[args.ticket] = nil
	end
	return { base64 = Font.base64(p), last = i >= #job.parts }
end

function M.cancel(args: any): any
	jobs[args.ticket or ""] = nil
	return { ok = true }
end

return M
