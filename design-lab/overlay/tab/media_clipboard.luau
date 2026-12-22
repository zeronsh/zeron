--!nonstrict
-- Lane 12: pictures and SVG in and out of the board through the system
-- clipboard, drag and drop and the file picker (the format's paste, drop and
-- "Copy as PNG / JSON").
--
-- In: a PNG, JPEG, WebP or GIF (file, drop or clipboard picture) becomes a
-- rectangle with a local image fill at its pixel size, an SVG becomes
-- editable vector layers; both land on the active board (the selected frame,
-- the frame under the drop point, or the frame in the middle of the view) in
-- one undo step. Out: Copy as PNG (2x, Ctrl+Shift+C) and Copy as JSON (the file format
-- node JSON). Ctrl+C also puts the layers on the system clipboard, so Ctrl+V
-- in another Lab window pastes them, and Ctrl+V of a copied picture or SVG
-- markup places it here; anything else keeps the board's own paste.

local ui = require("./pointer").ui
local zeron = require("../zeron")("design-lab")

local M = {}

-- The system clipboard type that marks layers copied in a Lab (a Lab clip).
M.MARK = "application/x-design-lab-clip"
M.IMAGE_TYPES = { png = "image/png", jpg = "image/jpeg", jpeg = "image/jpeg", webp = "image/webp", gif = "image/gif" }
-- Largest picture the window renders in one piece (4 bytes a pixel, 32 MiB).
M.MAX_PIXELS = 8388608
M.MAX_FILES = 24

local function service(): any
	return zeron.service()
end

local function message(err: any): string
	if type(err) == "table" then
		return tostring(err.message or err.error or err[1] or "failed")
	end
	local s = tostring(err)
	return (string.gsub(s, "^[%w_]+: ", ""))
end
M.message = message

local function toast(ctx: any, title: string, body: string?, tone: string?)
	if ctx.toast then
		ctx.toast(title, body, tone)
	end
end

-- The page new layers go on (lane 02/05's `source.page`), or nil.
local function page_of(ctx: any): string?
	local p = ctx.source and (ctx.source :: any).page
	local ok, v = pcall(function(): any
		return if type(p) == "table" and p.peek then p:peek() else nil
	end)
	return if ok and type(v) == "string" then v else nil
end
M.page_of = page_of

-- The kind of a file by its name: "image", "svg" or nil.
function M.kind(name: string?): string?
	local ext = string.lower(string.match(name or "", "%.([%w]+)$") or "")
	if ext == "svg" then
		return "svg"
	elseif M.IMAGE_TYPES[ext] then
		return "image"
	end
	return nil
end

-- A file's own name (a picked or dropped file, or a path).
local function media_name(f: any): string
	local name = if type(f) == "table" then (f.name or f.path) else tostring(f)
	return string.match(tostring(name), "[^/\\]+$") or tostring(name)
end

-- Figma's text/html clipboard (a data-buffer span holding (figma)...(/figma)),
-- the same test as lane 21's fig_flow.is_figma.
function M.is_figma(html: any): boolean
	return type(html) == "string" and string.find(html, "(figma)", 1, true) ~= nil and string.find(html, "data-buffer", 1, true) ~= nil
end

-- Whether clipboard text is SVG markup.
function M.is_svg(text: any): boolean
	if type(text) ~= "string" or #text < 10 then
		return false
	end
	local head = string.lower(string.sub(text, 1, 2048))
	head = string.gsub(head, "^%s+", "")
	head = string.gsub(head, "^\239\187\191", "")
	return (string.sub(head, 1, 4) == "<svg" or string.sub(head, 1, 5) == "<?xml" or string.sub(head, 1, 9) == "<!doctype")
		and string.find(head, "<svg", 1, true) ~= nil
end

-- The size a picture of w x h lands at: its pixels, scaled down (never up) to
-- fit `room` (a board's or the view's w, h) when given.
function M.fit_size(w: number, h: number, room: { w: number, h: number }?): (number, number)
	w, h = math.max(1, w), math.max(1, h)
	if room and room.w > 0 and room.h > 0 then
		local s = math.min(1, room.w / w, room.h / h)
		w, h = w * s, h * s
	end
	return math.max(1, math.floor(w + 0.5)), math.max(1, math.floor(h + 0.5))
end

-- The board a point lands on: the deepest upright frame whose box holds it
-- (nil: the open canvas). `ix` is the Canvas's index.
function M.frame_at(ix: any, x: number, y: number): any?
	if type(ix) ~= "table" or type(ix.order) ~= "table" then
		return nil
	end
	local best, depth = nil, -1
	for _, id in ix.order do
		local n = ix.by[id]
		if n and n.it and n.it.t == "frame" and not n.turned and not string.find(id, "/", 1, true) then
			local b = n.bounds
			if x >= b[1] and y >= b[2] and x <= b[1] + b[3] and y <= b[2] + b[4] then
				local d = n.it.d or 0
				if d >= depth then
					best, depth = n, d
				end
			end
		end
	end
	return best
end

-- Where new layers go: { parent, x, y, room } in Canvas coordinates. `at` is
-- a Canvas point (a drop), else the selected frame or the view's middle.
function M.target(ctx: any, at: { x: number, y: number }?): any
	local api = ctx.api and ctx.api()
	local ix = api and api.index and api.index:peek()
	local view = api and api.view and api.view:peek()
	local frame = nil
	local px, py = nil, nil
	if at then
		px, py = at.x, at.y
		frame = M.frame_at(ix, px, py)
	else
		local sel = ctx.selection()
		if #sel == 1 and ix and ix.by[sel[1]] and ix.by[sel[1]].it.t == "frame" then
			frame = ix.by[sel[1]]
		end
		if view then
			local ok, size = pcall(function(): any
				return ui.window.size:peek()
			end)
			local ww = if ok and type(size) == "table" then size.width else 1200
			local wh = if ok and type(size) == "table" then size.height else 800
			px, py = (ww / 2 - view.x) / view.zoom, (wh / 2 - view.y) / view.zoom
			if not frame then
				frame = M.frame_at(ix, px, py)
			end
		end
		if frame then
			local b = frame.bounds
			px, py = b[1] + b[3] / 2, b[2] + b[4] / 2
		end
	end
	local room = nil
	if frame then
		room = { w = frame.bounds[3], h = frame.bounds[4] }
	elseif view then
		room = { w = 1600, h = 1200 }
	end
	return { parent = frame and frame.id, x = px or 0, y = py or 0, room = room }
end

-- A clip (engine/ops.luau RUN.paste) that adds `nodes`, each with its
-- Canvas box { x, y, w, h }.
function M.clip(nodes: { any }, boxes: { { number } }): any
	return { zeronDesignClip = 1, source = "p12-media", nodes = nodes, detached = nodes, boxes = boxes, tokens = {} }
end

-- Layers in, one edit: `items` = { { node, w, h } }, placed side by side
-- (16 apart) centred on the target point.
function M.place(ctx: any, items: { any }, at: { x: number, y: number }?, label: string)
	if #items == 0 then
		return
	end
	local t = M.target(ctx, at)
	local total, tallest = 0, 0
	for i, item in items do
		item.w, item.h = M.fit_size(item.w, item.h, t.room)
		-- (a service reply is read-only on the host: the node is copied before it's sized)
		item.node = table.clone(item.node)
		item.node.width, item.node.height = item.w, item.h
		total += item.w + (if i > 1 then 16 else 0)
		tallest = math.max(tallest, item.h)
	end
	local x = t.x - total / 2
	local nodes, boxes = {}, {}
	for _, item in items do
		table.insert(nodes, item.node)
		table.insert(boxes, { math.floor(x + 0.5), math.floor(t.y - item.h / 2 + 0.5), item.w, item.h })
		x += item.w + 16
	end
	ctx.source.edit({ { op = "paste", clip = M.clip(nodes, boxes), parent = t.parent, page = if t.parent then nil else page_of(ctx) } }, label, {
		done = function(ok: boolean, res: any)
			if not ok then
				toast(ctx, `{label} failed`, message(res), "danger")
				return
			end
			local made = type(res) == "table" and res.ids
			if type(made) == "table" and #made > 0 and ctx.source.select then
				local top = {}
				for i = 1, math.min(#made, #nodes) do
					table.insert(top, made[i])
				end
				ctx.source.select(top)
			end
		end,
	})
end

-- A picture (base64) stored for this Design: done(item | nil, why).
function M.store(ctx: any, base64: string, name: string?, done: (item: any?, why: string?) -> ())
	service():call("image_put", { did = ctx.source.did, base64 = base64, localMedia = true }, { timeout = 60 }):after(function(img: any)
		if type(img) ~= "table" or not img.key then
			done(nil, "the picture wasn't stored")
			return
		end
		if img.warning then
			toast(ctx, "Large GIF", img.warning)
		end
		local node = {
			type = "rectangle",
			name = name or "Image",
			fill = { type = "image", url = "media:" .. img.key, mode = "cover" },
		}
		done({ node = node, w = tonumber(img.w) or 100, h = tonumber(img.h) or 100 }, nil)
	end, function(err: any)
		done(nil, message(err))
	end)
end

-- SVG markup as editable layers: done(item | nil, why).
function M.vector(svg: string, name: string?, done: (item: any?, why: string?) -> ())
	service():call("p12_svg", { svg = svg, name = name }, { timeout = 60 }):after(function(r: any)
		if type(r) ~= "table" or type(r.node) ~= "table" then
			done(nil, "the SVG has nothing to draw")
			return
		end
		done({ node = r.node, w = r.w, h = r.h }, nil)
	end, function(err: any)
		done(nil, message(err))
	end)
end

-- Files (from the picker or a drop) onto the board in one edit.
function M.files(ctx: any, files: { any }, at: { x: number, y: number }?)
	local list = {}
	local skipped = 0
	for _, f in files or {} do
		local name = media_name(f)
		local kind = M.kind(name)
		if kind and #list < M.MAX_FILES then
			table.insert(list, { file = f, name = string.gsub(name, "%.[%w]+$", ""), kind = kind })
		else
			skipped += 1
		end
	end
	if #list == 0 then
		toast(ctx, "Nothing to place", "Use PNG, JPEG, WebP, GIF or SVG files.", "danger")
		return
	end
	local items, failed, left = {}, {}, #list
	local function finish()
		left -= 1
		if left > 0 then
			return
		end
		local ordered = {}
		for i = 1, #list do
			if items[i] then
				table.insert(ordered, items[i])
			end
		end
		M.place(ctx, ordered, at, if #ordered == 1 then "Place image" else `Place {#ordered} files`)
		if #failed > 0 or skipped > 0 then
			local body = table.concat(failed, ", ")
			if skipped > 0 then
				body = (if body ~= "" then body .. ". " else "") .. `{skipped} file(s) skipped`
			end
			toast(ctx, `{#failed + skipped} file(s) not placed`, body, "danger")
		end
	end
	for i, entry in list do
		local function got(item: any?, why: string?)
			if item then
				items[i] = item
			else
				table.insert(failed, `{entry.name}: {why or "unreadable"}`)
			end
			finish()
		end
		if entry.kind == "svg" then
			local ok, promise = pcall(ui.read_file, entry.file)
			if not ok then
				got(nil, "this build can't read dropped files; use Insert image or SVG")
				continue
			end
			promise:after(function(text: any)
				if type(text) ~= "string" or text == "" then
					got(nil, "empty file")
				else
					M.vector(text, entry.name, got)
				end
			end, function(err: any)
				got(nil, message(err))
			end)
		else
			local ok, promise = pcall(ui.read_file, entry.file, { base64 = true } :: any)
			if not ok then
				got(nil, "this build can't read dropped files; use Insert image or SVG")
				continue
			end
			promise:after(function(data: any)
				if type(data) ~= "string" or data == "" or string.find(data, "[^%w%+/=\r\n]") then
					got(nil, "this build reads files only as text")
				else
					M.store(ctx, data, entry.name, got)
				end
			end, function(err: any)
				got(nil, message(err))
			end)
		end
	end
end

-- Drops and copied files go to one owner per kind (contract with lane 03):
-- pictures and SVG become layers here; designs, fonts and the rest go to
-- lane 03's file session (tab/file_session.luau `drop`) when it is there.

-- (media, rest): the files this module places, and every other file.
function M.route(files: { any }): ({ any }, { any })
	local media, rest = {}, {}
	for _, f in files or {} do
		if M.kind(media_name(f)) then
			table.insert(media, f)
		else
			table.insert(rest, f)
		end
	end
	return media, rest
end

-- The window's services from other lanes, which this module can't require: lane 03's file
-- session requires it back, and lane 08's patch makes tab/ia_clip reach lane 03 through the
-- extension index. tab/p12_host.luau, which the Shell runs above all of them, provides them:
--   documents  lane 03's file session (its `drop`), or nil without lane 03
--   ia_newer   true while the board's own (in-app) copy is newer than the system clipboard
local services: { documents: any?, ia_newer: (() -> boolean)? } = {}
function M.provide(s: any)
	local fs = type(s) == "table" and s.documents
	local newer = type(s) == "table" and s.ia_newer
	services = {
		documents = if type(fs) == "table" and type(fs.drop) == "function" then fs else nil,
		ia_newer = if type(newer) == "function" then newer else nil,
	}
end
local function documents(): any?
	return services.documents
end
M.documents = documents

-- One dispatch for files that arrive in the editor (a drop on the board, a
-- paste of files a file manager copied): `at` is a Canvas point or nil.
function M.dispatch(ctx: any, files: { any }, at: { x: number, y: number }?)
	local media, rest = M.route(files)
	if #media > 0 then
		M.files(ctx, media, at)
	end
	if #rest > 0 then
		local fs = documents()
		if fs then
			-- (lane 03 routes media back here first; `rest` holds none, so
			-- every file is delivered once and nothing comes back)
			local ok, err = pcall(fs.drop, rest, "editor", zeron.context("panel"), ctx.source, nil, ctx)
			if not ok then
				toast(ctx, "Couldn't open the files", message(err), "danger")
			end
		else
			toast(ctx, `{#rest} file(s) not supported here`, "Drop PNG, JPEG, WebP, GIF or SVG files.", "danger")
		end
	end
end

local function canvas_ctx(source: any, index: () -> any, view: any, selection: () -> { string }): any
	return {
		source = source,
		selection = selection,
		api = function(): any
			return { index = { peek = index }, view = view }
		end,
		toast = function(title: string, body: string?, tone: string?)
			pcall(function()
				require("./toast").show({ title = title, body = body, tone = tone :: any })
			end)
		end,
	}
end

-- The open board, as canvas.luau last drew it: drops outside the board (on a
-- panel, through lane 03's editor drop zone) still land on it.
M.canvas = nil :: any
local boards = require("./pointer").still_open.of(M)
function M.attach(source: any, index: () -> any, view: any, selection: () -> { string })
	boards.put("canvas", view, { source = source, index = index, view = view, selection = selection })
end
-- That board closed (`view` is its own, also beside another board of the same Design).
function M.detach(view: any)
	boards.drop("canvas", view)
end

-- The board's `on_file_drop` (canvas.luau builds it on every draw, which
-- also tells this module which board is open). `to_canvas(x, y)` maps the
-- element's local point to Canvas coordinates.
function M.drop_handler(source: any, index: () -> any, view: any, selection: () -> { string }, to_canvas: (number, number) -> (number, number)): (files: any, e: any) -> ()
	M.attach(source, index, view, selection)
	return function(files: any, e: any)
		local x, y = to_canvas(e and e.local_x or 0, e and e.local_y or 0)
		M.drop(source, files, x, y, index, view, selection)
	end
end

-- Pictures and SVG dropped outside the board (lane 03's editor drop zone
-- hands them here): onto the selected frame or the middle of the view.
-- Returns false when no board is open, so the caller keeps its own path.
function M.drop_media(files: { any }): boolean
	local c = M.canvas
	if not c then
		return false
	end
	M.files(canvas_ctx(c.source, c.index, c.view, c.selection), files, nil)
	return true
end

-- Files dropped on the Canvas at Canvas point (x, y). Called by canvas.luau
-- with what it has; pictures land on the board under the point, the rest
-- goes to its owner.
function M.drop(source: any, files: { any }, x: number, y: number, index: () -> any, view: any, selection: () -> { string })
	M.attach(source, index, view, selection)
	M.dispatch(canvas_ctx(source, index, view, selection), files, { x = x, y = y })
end

-- Files a file manager copied, when a host offers them as readable files
-- through `ui.clipboard.read_files` (none does yet: a reader that picks
-- clipboard files must be tied to the person's paste, which the host can't
-- check outside text editors); nil without it.
function M.copied_files(): { any }?
	local board = ui.clipboard
	local ok, read = pcall(function(): any
		return (board :: any).read_files
	end)
	if not ok or type(read) ~= "function" then
		return nil
	end
	local okr, files = pcall(read)
	if okr and type(files) == "table" and #files > 0 then
		return files
	end
	return nil
end

-- Names of files a file manager put on the clipboard as text (file:// URIs
-- or absolute paths, one a line), or nil when the text is something else.
function M.file_uris(text: any): { string }?
	if type(text) ~= "string" or text == "" or #text > 65536 then
		return nil
	end
	local names = {}
	for line in string.gmatch(text, "[^\r\n]+") do
		if string.sub(line, 1, 1) ~= "#" then
			local path = string.match(line, "^file://[^/]*(/.+)$") or string.match(line, "^(/[^%c]+)$")
			if not path then
				return nil
			end
			table.insert(names, (string.match(path, "[^/]+$") or path))
		end
	end
	return if #names > 0 then names else nil
end

-- The file picker, then onto the board.
function M.insert(ctx: any)
	local ok, promise = pcall(ui.open_files, {
		title = "Insert image or SVG",
		multiple = true,
		filters = { { "Images and SVG", { "png", "jpg", "jpeg", "webp", "gif", "svg" } } },
	} :: any)
	if not ok then
		toast(ctx, "Insert failed", message(promise), "danger")
		return
	end
	promise:after(function(files: any)
		if type(files) == "table" and #files > 0 then
			M.files(ctx, files, nil)
		end
	end, function(err: any)
		toast(ctx, "Insert failed", message(err), "danger")
	end)
end

-- Replace a fill's picture: one file from the picker, stored; done(url).
function M.replace(ctx: any, _id: string, done: (url: string) -> ())
	local ok, promise = pcall(ui.open_files, {
		title = "Replace image",
		filters = { { "Images", { "png", "jpg", "jpeg", "webp", "gif" } } },
	} :: any)
	if not ok then
		toast(ctx, "Replace failed", message(promise), "danger")
		return
	end
	promise:after(function(files: any)
		local f = type(files) == "table" and files[1]
		if not f then
			return
		end
		local okr, read = pcall(ui.read_file, f, { base64 = true } :: any)
		if not okr then
			toast(ctx, "Replace failed", message(read), "danger")
			return
		end
		read:after(function(data: any)
			if type(data) ~= "string" or data == "" or string.find(data, "[^%w%+/=\r\n]") then
				toast(ctx, "Replace failed", "This build reads files only as text.", "danger")
				return
			end
			M.store(ctx, data, nil, function(item: any?, why: string?)
				if item then
					done(item.node.fill.url)
				else
					toast(ctx, "Replace failed", why, "danger")
				end
			end)
		end, function(err: any)
			toast(ctx, "Replace failed", message(err), "danger")
		end)
	end, function(err: any)
		toast(ctx, "Replace failed", message(err), "danger")
	end)
end

-- A Bitmap as PNG base64 (drawn once at its own size, scaled down past the
-- window's picture limit): done(base64?, w, h).
function M.encode(bitmap: any, done: (b64: string?, w: number, h: number) -> ())
	local w, h = bitmap.w, bitmap.h
	local s = 1
	if w * h > M.MAX_PIXELS then
		s = math.sqrt(M.MAX_PIXELS / (w * h))
	end
	local ow, oh = math.max(1, math.floor(w * s)), math.max(1, math.floor(h * s))
	local ok, promise = pcall(ui.render_canvas, function(c: any)
		c:image(bitmap, 0, 0, ow, oh, { fit = "fill" })
	end, { width = ow, height = oh } :: any)
	if not ok then
		done(nil, w, h)
		return
	end
	promise:after(function(b64: any)
		done(if type(b64) == "string" and b64 ~= "" then b64 else nil, w, h)
	end, function()
		done(nil, w, h)
	end)
end

local function clipboard(fn: string, ...): (boolean, any)
	local board = ui.clipboard
	if type(board) ~= "table" and type(board) ~= "userdata" then
		return false, "no clipboard"
	end
	local f = board[fn]
	if type(f) ~= "function" then
		return false, "no clipboard " .. fn
	end
	return pcall(f, ...)
end
M.clipboard = clipboard

local function into(ctx: any): string?
	local s = ctx.selection()
	return if #s == 1 then s[1] else nil
end

-- The editor's own hooks (tab/p12_host.luau, attached by the Shell to its extension ctx): this
-- module requires neither lane 14's library code nor lane 08's Canvas code, which both reach it back.
-- Whether the editor `ctx` is still mounted: its Shell marks it closed when it unmounts.
local function editor_alive(ctx: any): boolean
	return not (type(ctx) == "table" and ctx.p12_closed == true)
end
M.editor_alive = editor_alive

-- The board's own paste for the editor `ctx`, as its Ctrl+V runs it, with the target and page
-- taken at the key: through the editor's library paste (lane 14: dependencies and variable
-- conflicts, its dialog in this editor) when its Shell attached one, else the plain paste edit.
-- One of the two runs, once; a cancelled dialog pastes nothing; a closed editor pastes nothing.
function M.board_paste(ctx: any, target: string?, page: string?)
	if not editor_alive(ctx) then
		return
	end
	local function plain()
		ctx.source.edit({ { op = "paste", into = target, page = page } }, "Paste", {
			done = function(okd: boolean, res: any)
				if not okd and not string.find(string.lower(tostring(message(res))), "nothing to paste", 1, true) then
					toast(ctx, "Paste failed", message(res), "danger")
				end
			end,
		})
	end
	local hook = ctx.p12_board_paste
	if type(hook) == "function" then
		hook(target, page, plain)
	else
		plain()
	end
end


-- The Lab clip this window last put on the system clipboard (Ctrl+C/X):
-- pasting it back is the board's own paste (the service clipboard holds
-- the same layers), so lane 05's page and replace rules apply unchanged.
M.last_mark = nil :: string?

-- A picture from the clipboard onto the board: done(true) when one was there.
function M.paste_picture(ctx: any, done: ((found: boolean) -> ())?)
	local ok, promise = clipboard("read_image")
	if not ok or not promise then
		if done then
			done(false)
		end
		return
	end
	promise:after(function(bitmap: any)
		if bitmap == nil then
			if done then
				done(false)
			end
			return
		end
		M.encode(bitmap, function(b64: string?, w: number, h: number)
			if not b64 then
				toast(ctx, "Paste failed", "The picture couldn't be encoded.", "danger")
				if done then
					done(true)
				end
				return
			end
			M.store(ctx, b64, "Pasted image", function(item: any?, why: string?)
				if not editor_alive(ctx) then
					-- (its tab closed meanwhile: nothing lands anywhere)
				elseif item then
					item.w, item.h = w, h
					M.place(ctx, { item }, nil, "Paste image")
				else
					toast(ctx, "Paste failed", why, "danger")
				end
				if done then
					done(true)
				end
			end)
		end)
	end, function()
		if done then
			done(false)
		end
	end)
end

-- Paste from the system clipboard only (the palette's Paste image or SVG):
-- a Lab clip, SVG markup or a picture.
function M.paste(ctx: any)
	local okm, mark = clipboard("read_type", M.MARK)
	if okm and type(mark) == "string" and mark ~= "" then
		M.paste_clip(ctx, mark)
		return
	end
	if M.paste_files(ctx) then
		return
	end
	local okt, text = clipboard("read")
	if okt and M.is_svg(text) then
		M.vector(text, "Pasted SVG", function(item: any?, why: string?)
			if item then
				M.place(ctx, { item }, nil, "Paste SVG")
			else
				toast(ctx, "Paste failed", why, "danger")
			end
		end)
		return
	end
	M.paste_picture(ctx, function(found: boolean)
		if not found then
			toast(ctx, "Nothing to paste", "Copy a picture, SVG markup or layers first.")
		end
	end)
end

-- Layers another Lab put on the system clipboard (the clip's JSON text). The window SDK has no
-- JSON decoder, so the service reads and checks it (p12_clip); then one paste edit, onto the
-- current page or into the selection as the board's paste does. A bad clip is only a message:
-- nothing else is pasted in its place.
M.MAX_CLIP = 16 * 1024 * 1024
function M.paste_clip(ctx: any, text: string)
	if type(text) ~= "string" or #text > M.MAX_CLIP then
		toast(ctx, "Paste failed", "The copied layers are too large to paste.", "danger")
		return
	end
	service():call("p12_clip", { did = ctx.source.did, text = text }, { timeout = 60 }):after(function(r: any)
		local clip = type(r) == "table" and r.clip
		if type(clip) ~= "table" or clip.zeronDesignClip ~= 1 then
			toast(ctx, "Paste failed", "The copied layers couldn't be read.", "danger")
			return
		end
		ctx.source.edit({ { op = "paste", clip = clip, into = into(ctx), page = page_of(ctx) } }, "Paste", {
			done = function(okd: boolean, res: any)
				if not okd then
					toast(ctx, "Paste failed", message(res), "danger")
				end
			end,
		})
	end, function(err: any)
		toast(ctx, "Paste failed", message(err), "danger")
	end)
end

-- Copied files (a file manager's copy) into the editor: true when there were.
function M.paste_files(ctx: any): boolean
	local files = M.copied_files()
	if not files then
		return false
	end
	M.dispatch(ctx, files, nil)
	return true
end

-- Ctrl+V before the board's own paste. Returns true when it handles it;
-- false leaves the paste to the board (and the lanes patching it).
function M.on_paste(ctx: any): boolean
	local newer = services.ia_newer
	if newer and newer() then
		return false -- (the board's own copy is newer: the board pastes it)
	end
	local okh, html = clipboard("read_html")
	if okh and M.is_figma(html) then
		return false -- (Figma layers: lane 21's key pastes them as editable layers, not their picture)
	end
	local okm, mark = clipboard("read_type", M.MARK)
	if not okm then
		return false -- (no clipboard grant: the board's own paste)
	end
	if type(mark) == "string" and mark ~= "" then
		if mark == M.last_mark then
			return false -- (this window's own copy: the board pastes it)
		end
		M.paste_clip(ctx, mark)
		return true
	end
	if M.paste_files(ctx) then
		return true
	end
	local okt, text = clipboard("read")
	if not okt then
		return false
	end
	if M.is_svg(text) then
		M.vector(text, "Pasted SVG", function(item: any?, why: string?)
			if item then
				M.place(ctx, { item }, nil, "Paste SVG")
			else
				toast(ctx, "Paste failed", why, "danger")
			end
		end)
		return true
	end
	local names = M.file_uris(text)
	if names then
		local media = 0
		for _, n in names do
			if M.kind(n) then
				media += 1
			end
		end
		if media > 0 then
			-- (Copied files whose bytes this host doesn't hand over.)
			toast(ctx, "Copied files can't be read here", "Use Insert image or SVG, or drop the files on the board.", "danger")
			return true
		end
		return false
	end
	if type(text) == "string" and text ~= "" then
		return false
	end
	-- No text: a picture, or else the board's own paste (lane 14's library paste included), into
	-- the target and page of the key, and nothing once this editor's tab has closed.
	local target, page = into(ctx), page_of(ctx)
	M.paste_picture(ctx, function(found: boolean)
		if not found and editor_alive(ctx) then
			M.board_paste(ctx, target, page)
		end
	end)
	return true
end

-- Ctrl+C / Ctrl+X: the layers also go on the system clipboard (design file JSON as
-- text, the Lab clip under M.MARK). The board's own copy still runs.
function M.on_copy(ctx: any, ids: { string })
	if #ids == 0 then
		return
	end
	-- (Cleared first: a stale clip from an earlier copy must never win.)
	if not clipboard("write", "") then
		return
	end
	service():call("p12_copy", { did = ctx.source.did, ids = ids, clip = true }):after(function(r: any)
		if type(r) == "table" and type(r.text) == "string" then
			local types = {}
			if type(r.clip) == "string" then
				types[M.MARK] = r.clip
			end
			if clipboard("write", { text = r.text, types = types }) then
				M.last_mark = r.clip
			end
		end
	end, function() end)
end

-- Copy as JSON: the file format node JSON on the clipboard.
function M.copy_json(ctx: any, ids: { string })
	if #ids == 0 then
		toast(ctx, "Select layers to copy")
		return
	end
	service():call("p12_copy", { did = ctx.source.did, ids = ids }):after(function(r: any)
		local ok, err = clipboard("write", { text = r.text, types = { ["application/json"] = r.text } })
		if ok then
			toast(ctx, "Copied as JSON")
		else
			toast(ctx, "Failed to copy JSON", message(err), "danger")
		end
	end, function(err: any)
		toast(ctx, "Failed to copy JSON", message(err), "danger")
	end)
end

-- The largest scale up to `want` at which w x h stays within one picture.
function M.scale_for(w: number, h: number, want: number): number
	local s = want
	while s > 0.05 and (w * s) * (h * s) > M.MAX_PIXELS do
		s = s * 0.8
	end
	return s
end

-- Copy as PNG: the selection drawn together at 2x, as one picture.
function M.copy_png(ctx: any, ids: { string })
	local api = ctx.api and ctx.api()
	if #ids == 0 then
		toast(ctx, "Select layers to copy")
		return
	end
	if not api or not api.render_layer then
		toast(ctx, "Failed to copy PNG", "The board isn't ready.", "danger")
		return
	end
	local parts = {}
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	for _, id in ids do
		local ok, measured, d = pcall(api.render_layer, id, 1, { measure = true, draw = true })
		if ok and measured == true and type(d) == "table" and type(d.draw) == "function" then
			table.insert(parts, d)
			x0, y0 = math.min(x0, d.x or 0), math.min(y0, d.y or 0)
			x1, y1 = math.max(x1, (d.x or 0) + d.w), math.max(y1, (d.y or 0) + d.h)
		end
	end
	if #parts == 0 then
		toast(ctx, "Failed to copy PNG", "Nothing visible to draw.", "danger")
		return
	end
	local w, h = math.max(1, x1 - x0), math.max(1, y1 - y0)
	local scale = M.scale_for(w, h, 2)
	ui.task(function()
		local ok, err = pcall(function()
			local b64 = ui.render_canvas(function(c: any)
				for _, d in parts do
					d.draw(c)
				end
			end, { width = w, height = h, scale = scale, x = x0, y = y0 } :: any):await()
			assert(type(b64) == "string" and b64 ~= "", "nothing was drawn")
			local bitmap = ui.decode_image(b64):await()
			local okw, promise = clipboard("write_image", bitmap)
			assert(okw, promise)
			assert(promise:await() ~= false, "the clipboard refused the picture")
		end)
		if ok then
			toast(ctx, "Copied as PNG")
		else
			toast(ctx, "Failed to copy PNG", message(err), "danger")
		end
	end)
end

return M
