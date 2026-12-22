--!nonstrict
-- Lane 23 service side: slides (152-154) and web delivery (148-149, 167).
--
-- Calls (service:call(name, args)):
--   slides  { did, scope = "page" | "document", page? }
--           -> { did, version, slides = { {id, name, w, h, page, page_name, skip?, index, number?} }, count, shown, pages }
--   deliver { did, ids?, scope?, page?, css = "css" | "tailwind", assets = "embed" | "relative" | "absolute" | "keep",
--             center?, names?, ids_attr?, motion?, trigger = "load" | "view", stagger?, responsive?, fonts?,
--             target = "file" | "zip" | "folder", folder? }
--           -> { html?, files? = { {path, base64} }, name, written? = { paths }, folder?, preflight = { {level, text} } }
-- Deck edits go through the ordinary `edit` call with { op = "slides", ... }
-- (engine/ops.luau RUN.slides, patched by parity/p23_slides_html.py): one
-- undo step each, saved with the Design.
-- Agent tools: design_slides (read and reorder the deck) and
-- design_web_export (a page with its pictures and motion, written to a folder).
local Deck = require("../deck")
local Web = require("../web_deliver")
local Motion = require("../web_motion")
local Shaders = require("../shader_html")

local M = { id = "23-slides" }

M.MAX_EMBED = 48 * 1024 * 1024

local function list(v: any): { any }
	return if type(v) == "table" then v else {}
end

-- The scope's frames for HTML: explicit ids (kept in the order given), else
-- the deck's slide frames for the page or the document (linked library
-- roots, Components and hidden frames left out).
function M.frame_ids(doc: any, args: any): { string }
	local ids = {}
	if type(args.ids) == "table" and #args.ids > 0 then
		for _, id in args.ids do
			if type(id) == "string" then
				table.insert(ids, id)
			end
		end
		return ids
	end
	local scope = if args.scope == "document" then "document" else { page = args.page }
	for _, f in Deck.deck(doc, scope, { all = true }) do
		table.insert(ids, f.id)
	end
	return ids
end

-- The opacity each node is drawn with, by id.
function M.opacities(doc: any): { [string]: number }
	local out = {}
	local function walk(n: any)
		if type(n) ~= "table" then
			return
		end
		if type(n.id) == "string" and type(n.opacity) == "number" then
			out[n.id] = n.opacity
		end
		for _, c in list(n.children) do
			walk(c)
		end
	end
	walk({ children = doc.children })
	return out
end

-- The data-id attributes of a page, in page order.
function M.ids_in(html: string): { string }
	local out, seen = {}, {}
	for id in string.gmatch(html, ' data%-id="([^"]*)"') do
		id = string.gsub(id, "&quot;", '"')
		id = string.gsub(id, "&lt;", "<")
		id = string.gsub(id, "&gt;", ">")
		id = string.gsub(id, "&amp;", "&")
		if not seen[id] then
			seen[id] = true
			table.insert(out, id)
		end
	end
	return out
end

local function insert_before(html: string, needle: string, text: string, last: boolean?): string
	local at
	if last then
		local from = 1
		while true do
			local s = string.find(html, needle, from, true)
			if not s then
				break
			end
			at, from = s, s + 1
		end
	else
		at = string.find(html, needle, 1, true)
	end
	if not at then
		return html .. text
	end
	return string.sub(html, 1, at - 1) .. text .. string.sub(html, at)
end

-- The page as text and the files it needs, from a Design and options.
-- `io` = { export(doc, ids, opts) -> html, timeline(did) -> decoded?, image(url) -> {mime, base64}?,
--          fonts? = { css(did, doc) -> string, missing(doc) -> list }, write?(path, data, b64) -> abs path }
function M.build(d: any, args: any, io: any): any
	local o = Web.options(args)
	if args.ids_attr == true then
		o.ids = true
	end
	local doc = d.doc
	local ids = M.frame_ids(doc, args)
	if #ids == 0 then
		error({ draft_error = "There are no frames to export on this page" }, 0)
	end
	local preflight = {}
	local function note(level: string, text: string)
		table.insert(preflight, { level = level, text = text })
	end
	if o.coerced then
		note("info", o.coerced)
	end
	local timeline = if o.motion then io.timeline(d.did) else nil
	local motion_ids = nil
	if type(timeline) == "table" and type(timeline.tracks) == "table" and next(timeline.tracks) ~= nil then
		motion_ids = {}
		for id in timeline.tracks do
			motion_ids[id] = true
		end
	end
	local export_opts = {
		css = o.css,
		scaffold = true,
		layerNames = o.names,
		layerIds = o.ids,
		motionIds = motion_ids,
		twcss = o.css == "tailwind",
		rootMarks = o.responsive or (motion_ids ~= nil and o.trigger == "view"),
	}
	local html = io.export(doc, ids, export_opts)
	if o.center then
		local s, e = string.find(html, Web.WRAP, 1, true)
		if s then
			html = string.sub(html, 1, s - 1) .. Web.WRAP_CENTER .. string.sub(html, e + 1)
		end
	end
	local head, tail = {}, {}
	-- Motion
	if motion_ids then
		local m = Motion.css(timeline, M.ids_in(html), { trigger = o.trigger, stagger = o.stagger }, M.opacities(doc))
		if #m.used > 0 then
			table.insert(head, "  <style>\n" .. m.css .. "  </style>")
			if m.js ~= "" then
				table.insert(tail, "  <script>\n" .. m.js .. "\n  </script>")
			end
			note("ok", `Motion on {#m.used} layer{if #m.used == 1 then "" else "s"}`)
		end
		if #m.skipped > 0 then
			note("info", `{#m.skipped} animated layer{if #m.skipped == 1 then " is" else "s are"} outside this export`)
		end
	end
	if o.responsive then
		table.insert(tail, "  <script>\n" .. Motion.RESPONSIVE_JS .. "\n  </script>")
	end
	-- Fonts
	local families = Web.families(doc)
	local missing_fonts = {}
	local embedded_css = ""
	if o.fonts and io.fonts then
		local ok, css = pcall(io.fonts.css, d.did, doc)
		if ok and type(css) == "string" then
			embedded_css = css
		end
		local okm, miss = pcall(io.fonts.missing, doc)
		if okm and type(miss) == "table" then
			for _, m in miss do
				if type(m) == "table" and type(m.family) == "string" then
					table.insert(missing_fonts, m.family)
				end
			end
		end
	else
		for _, f in families do
			if not Web.SYSTEM_FONTS[f] then
				table.insert(missing_fonts, f)
			end
		end
	end
	if embedded_css ~= "" then
		table.insert(head, 1, "  <style>\n" .. embedded_css .. "\n  </style>")
		note("ok", "Fonts embedded")
	end
	if #missing_fonts > 0 then
		table.sort(missing_fonts)
		note("warn", `Not embedded: {table.concat(missing_fonts, ", ")}. Viewers need them installed`)
	end
	if #head > 0 then
		html = insert_before(html, "</head>", table.concat(head, "\n") .. "\n")
	end
	if #tail > 0 then
		html = insert_before(html, "</body>", table.concat(tail, "\n") .. "\n", true)
	end
	-- Pictures
	local files, map = {}, {}
	local missing, remote, total = {}, 0, 0
	local embedded = 0
	if o.assets ~= "keep" then
		local seen_path = {}
		for _, u in Web.urls(html) do
			local kind = Web.kind(u)
			local dmime, d64 = nil, nil
			if kind == "inline" and (o.assets == "relative" or o.assets == "absolute") and #u > Web.INLINE_MAX then
				dmime, d64 = Web.data_picture(u)
			end
			if dmime and d64 then
				-- (a large inline picture, lane 11's meshes: a file beside the page)
				local path = Web.asset_path("inline-" .. Web.short_hash(d64), dmime)
				if not seen_path[path] then
					seen_path[path] = true
					total += #d64
					table.insert(files, { path = path, base64 = d64 })
				end
				map[u] = path
			elseif kind == "remote" then
				remote += 1
			elseif kind == "local" then
				local img = io.image(u)
				if type(img) ~= "table" or type(img.base64) ~= "string" then
					table.insert(missing, u)
				elseif o.assets == "embed" then
					total += #img.base64
					map[u] = `data:{img.mime or "application/octet-stream"};base64,{img.base64}`
					embedded += 1
				else
					local path = Web.asset_path(img.key or u, img.mime)
					if not seen_path[path] then
						seen_path[path] = true
						total += #img.base64
						table.insert(files, { path = path, base64 = img.base64 })
					end
					map[u] = path
				end
			end
		end
	end
	if total > M.MAX_EMBED then
		error({ draft_error = `The pictures come to {math.floor(total / 1048576)} MiB: export a ZIP or a folder with pictures beside the page` }, 0)
	end
	if embedded > 0 then
		note("ok", `{embedded} picture{if embedded == 1 then "" else "s"} embedded`)
	elseif #files > 0 then
		note("ok", `{#files} picture{if #files == 1 then "" else "s"} in {Web.ASSET_DIR}/`)
	end
	-- Lane 15 shaders (reports/shader15.md, reports/shader-html.md): never
	-- dropped without a word
	local fx_notes = if type(export_opts.shaderHtml) == "table" then Shaders.notes(export_opts) else nil
	local fx_still = {}
	for _, f in (if fx_notes then fx_notes.flat else {}) do
		fx_still[f.src] = true
	end
	local shader_refs, lost_stills = 0, 0
	for i = #missing, 1, -1 do
		if fx_still[missing[i]] then
			table.remove(missing, i)
			lost_stills += 1
		elseif string.find(missing[i], "^lab:custom/") then
			table.remove(missing, i)
			shader_refs += 1
		end
	end
	if #missing > 0 then
		note("warn", `Missing: {table.concat(missing, ", ")}. References kept as they were`)
	end
	-- Lane 11 meshes the exporter couldn't draw at full size (marked in the CSS)
	local stand_ins, reduced = 0, 0
	local seen_mesh = {}
	for tag, how in string.gmatch(html, "/%*(mesh:[%w@%.x]+)!([%w%-]+)%*/") do
		if not seen_mesh[tag .. how] then
			seen_mesh[tag .. how] = true
			if how == "stand-in" then
				stand_ins += 1
			elseif how == "reduced" then
				reduced += 1
			end
		end
	end
	if stand_ins > 0 then
		note("warn", `{stand_ins} mesh gradient{if stand_ins == 1 then " is" else "s are"} a plain gradient stand-in: this export couldn't draw {if stand_ins == 1 then "it" else "them"}`)
	end
	if reduced > 0 then
		note("info", `{reduced} mesh gradient{if reduced == 1 then " is" else "s are"} drawn at a reduced size`)
	end
	local sh = Web.shaders(doc, ids)
	if fx_notes then
		local flat = #fx_notes.flat - lost_stills
		if flat > 0 and o.assets ~= "keep" then
			note("info", `{flat} shader effect{if flat == 1 then "" else "s"} exported as a still`)
		elseif #fx_notes.flat > 0 and o.assets == "keep" then
			note("info", `{#fx_notes.flat} shader effect{if #fx_notes.flat == 1 then "" else "s"} exported as a still reference`)
		end
		if lost_stills > 0 then
			note("warn", `{lost_stills} shader effect still{if lost_stills == 1 then " was" else "s were"} not found. References kept as they were`)
		end
		local by: { [string]: { string } } = {}
		for _, k in fx_notes.kept do
			by[k.reason] = by[k.reason] or {}
			table.insert(by[k.reason], k.name)
		end
		local SAY = {
			missing = "no still yet",
			stale = "an out-of-date still",
			unavailable = "a still this export can't place",
		}
		for _, reason in { "missing", "stale", "unavailable" } do
			local names = by[reason]
			if names then
				table.sort(names)
				note("warn", `Shader effect with {SAY[reason]}, exported as its plain content: {table.concat(names, ", ")}`
					.. (if reason == "unavailable" then "" else ". Open the board so it renders, then export again"))
			end
		end
	elseif sh.effects > 0 then
		note("warn", `{sh.effects} shader effect{if sh.effects == 1 then " is" else "s are"} left out: HTML can't run them`)
	end
	if sh.stills > 0 and o.assets ~= "keep" then
		note("info", `{sh.stills} shader fill{if sh.stills == 1 then "" else "s"} exported as a still`)
	end
	local no_still = math.max(sh.fills, shader_refs)
	if no_still > 0 then
		note("warn", `{no_still} shader fill{if no_still == 1 then " has" else "s have"} no still yet. Open the board so it renders, then export again`)
	end
	if remote > 0 then
		note("warn", `{remote} remote picture{if remote == 1 then " is" else "s are"} blocked by the page's offline policy`)
	end
	if o.assets == "relative" or o.assets == "absolute" then
		html = Web.allow_files(html)
	end
	if o.css == "tailwind" then
		note("ok", "Tailwind classes with generated CSS")
	end
	local name = if type(args.name) == "string" and args.name ~= "" then args.name else (d.name or "design")
	local out: any = { name = name, preflight = preflight, frames = #ids, options = o }
	if o.target == "folder" then
		if not io.write then
			error({ draft_error = "This Zeron can't write folders for plugins. Export a file or a ZIP" }, 0)
		end
		local folder, why = Web.clean_folder(args.folder or name, io.confined == true)
		if not folder then
			error({ draft_error = why }, 0)
		end
		local written = {}
		local base = nil
		for _, f in files do
			local abs = io.write(folder .. "/" .. f.path, f.base64, true)
			table.insert(written, abs)
			if not base then
				-- folder/assets/x.png -> folder
				base = Web.dirname(Web.dirname(abs))
			end
		end
		if o.assets == "absolute" and base then
			local abs_map = {}
			for u, rel in map do
				abs_map[u] = Web.file_url(base .. "/" .. rel)
			end
			map = abs_map
		end
		html = Web.rewrite(html, map)
		local page = io.write(folder .. "/index.html", html, false)
		table.insert(written, 1, page)
		out.written = written
		out.folder = Web.dirname(page)
		out.path = page
		return out
	end
	html = Web.rewrite(html, map)
	out.html = html
	out.files = if o.target == "zip" then files else nil
	return out
end

local function decode_timeline(zeron: any, did: string): any?
	local ok, rows = pcall(function()
		return zeron.db.query("SELECT data FROM design_timeline WHERE did = ?", { did }):await()
	end)
	if not ok or type(rows) ~= "table" or not rows[1] then
		return nil
	end
	local okd, t = pcall(zeron.json.decode, rows[1].data)
	return if okd and type(t) == "table" then t else nil
end

function M.install(env: any)
	local zeron, serve, held = env.zeron, env.serve, env.held
	local Designs = require("../designs")
	local Edit = require("../edit")
	local Ops = require("../ops")
	local Export = require("../export")
	local Resolve = require("../resolve")
	local Icons = require("../icons")
	local Images = require("../images")
	local Library = require("../library")
	local Agent = require("../agent")
	local okf, TypeFonts = pcall(function() return require("../type_fonts") end)
	if not okf or type(TypeFonts) ~= "table" or type(TypeFonts.font_face_css) ~= "function" then
		TypeFonts = nil
	end

	local function fail(msg: string)
		error("bad_params: " .. msg, 0)
	end

	local function summary(d: any, args: any): any
		local scope = if args.scope == "document" then "document" else { page = args.page }
		local s = Deck.summary(d.doc, scope)
		s.did, s.version = d.did, d.version
		s.scope = if scope == "document" then "document" else "page"
		return s
	end

	serve("slides", function(args: any)
		if type(args.did) ~= "string" then
			fail("slides needs did")
		end
		return summary(held(args.did), args)
	end, true)

	local function io_for(d: any, cwd: string?, confined: boolean?): any
		return {
			confined = confined,
			export = function(doc: any, ids: { string }, opts: any): string
				local roots = Resolve.new(doc):roots(doc)
				Icons.need(Icons.used(roots))
				opts.icons = Agent.icons
				return Export.html(doc, ids, opts)
			end,
			timeline = function(did: string): any?
				return decode_timeline(zeron, did)
			end,
			image = function(url: string): any?
				local links = Library.bind(d)
				local key = links[url]
				if type(key) ~= "string" then
					key = string.match(url, "^img:(.+)$") or string.match(url, "^media:(.+)$")
						or Web.still_picture(url)
				end
				if type(key) ~= "string" then
					return nil
				end
				return Images.get((string.gsub(key, "^img:", "")))
			end,
			fonts = if TypeFonts then {
				css = function(did: string, doc: any): string
					return TypeFonts.font_face_css(did, doc)
				end,
				missing = function(doc: any): any
					return if type(TypeFonts.missing) == "function" then TypeFonts.missing(doc) else {}
				end,
			} else nil,
			write = if type(zeron.write_file) == "function" then function(path: string, data: string, b64: boolean): string
				local target = path
				local absolute = string.find(path, "^[/\\~]") ~= nil or string.find(path, "^%a:[/\\]") ~= nil
				if confined and (absolute or string.find(path, "%.%.")) then
					error({ draft_error = "Use a folder name inside the export folder" }, 0)
				end
				if type(cwd) == "string" and not absolute then
					target = (string.gsub(cwd, "[/\\]+$", "")) .. "/design-exports/" .. path
				end
				return zeron.write_file(target, data, { base64 = b64 }):await().path
			end else nil,
		}
	end

	local function deliver(args: any, cwd: string?, confined: boolean?): any
		if type(args.did) ~= "string" then
			fail("deliver needs did")
		end
		local d = held(args.did)
		local ok, out = pcall(M.build, d, args, io_for(d, cwd, confined))
		if not ok then
			local msg = if type(out) == "table" and out.draft_error then out.draft_error else tostring(out)
			fail(msg)
		end
		return out
	end

	serve("deliver", function(args: any)
		return deliver(args, nil)
	end, true)

	-- The window's delivery options, per Design (not undoable, not exported).
	serve("deliver_prefs", function(args: any)
		if type(args.did) ~= "string" then
			fail("deliver_prefs needs did")
		end
		local key = "web:" .. args.did
		if type(args.prefs) == "table" then
			local clean = Web.options(args.prefs)
			clean.coerced = nil
			clean.folder = if type(args.prefs.folder) == "string" then string.sub(args.prefs.folder, 1, 240) else nil
			Designs.kv_set(key, clean)
			return { prefs = clean }
		end
		local saved = Designs.kv_get(key)
		return { prefs = if type(saved) == "table" then saved else Web.options({}) }
	end)

	-- One deck edit as the person's or an agent's undo step.
	local function edit_deck(d: any, op: any, label: string, by: string, chat: string?): any
		local draft = Edit.draft(d)
		op.op = "slides"
		local ok, err = pcall(Ops.run, draft, { op })
		if not ok then
			Designs.rollback(d)
			return nil, if type(err) == "table" and err.draft_error then err.draft_error else tostring(err)
		end
		draft:finish()
		local c = Designs.commit(d, label, by, chat)
		if env.tell_changed then
			env.tell_changed(d, c, by, label, chat)
		end
		return c, nil
	end
	M.edit_deck = edit_deck

	if type(zeron.tool) == "function" then
		zeron.tool({
			name = "design_slides",
			run = function(args: any, call: any): any
				if type(args) ~= "table" or type(args.did) ~= "string" then
					return { error = "design_slides needs did" }
				end
				if not Designs.exists(args.did) then
					return { error = "Design not found" }
				end
				local action = if type(args.action) == "string" then args.action else "list"
				if action == "list" then
					return summary(held(args.did), args)
				end
				return env.exclusive(args.did, function(): any
					local d = held(args.did)
					if args.expectedVersion ~= nil and args.expectedVersion ~= d.version then
						return { error = "Design changed. Read the slides again and retry.", version = d.version, did = d.did }
					end
					local op, label
					if action == "order" then
						op, label = { order = args.ids }, "Reorder slides"
					elseif action == "move" then
						op, label = { move = args.ids, before = args.before }, "Move slides"
					elseif action == "skip" or action == "unskip" then
						op, label = { skip = args.ids, value = action == "skip" }, if action == "skip" then "Skip slides" else "Show slides"
					elseif action == "reset" then
						op, label = { reset = true }, "Reset slide order"
					else
						return { error = "action is list, order, move, skip, unskip or reset" }
					end
					local _, err = edit_deck(d, op, label, "agent", call and call.chat)
					if err then
						return { error = err }
					end
					return summary(d, args)
				end)
			end,
		})
		zeron.tool({
			name = "design_web_export",
			run = function(args: any, call: any): any
				if type(args) ~= "table" or type(args.did) ~= "string" then
					return { error = "design_web_export needs did" }
				end
				if not Designs.exists(args.did) then
					return { error = "Design not found" }
				end
				local a = table.clone(args)
				a.target = "folder"
				local ok, out = pcall(deliver, a, call and call.cwd, true)
				if not ok then
					return { error = (string.gsub(tostring(out), "^bad_params: ", "")) }
				end
				return { path = out.path, folder = out.folder, written = out.written, preflight = out.preflight, frames = out.frames }
			end,
		})
	end
end

return M
