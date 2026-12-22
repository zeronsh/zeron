--!nonstrict
-- Image editing jobs (lane 18): remove background, replace background,
-- vectorize, restore, for one layer or a batch. Pixels are processed
-- locally: by the engine off the service's thread when it has
-- `zeron.image` (full resolution, PNG/JPEG/GIF/WebP), else in Luau
-- (imgcodec, imgops; up to 4.2 MP, larger pictures reduced and labelled).
-- The mask and the trace are always worked out by imgops on a small grid.
-- Only a prompt-made backdrop uses an image generator, and only the one the
-- person set up (the render controller, lane 17).
--
-- Every job captures its target: design, layer, the exact fill and the
-- design version. The result is applied under the design's lock, as one
-- undo step, only if that layer and fill are still what was captured.
-- Results never replace the source picture: each result image records its
-- source in `image_edits`, so Restore goes back to the original at any time.
--
--   local E = require("./imgedit").install(env, deps?)
--   env = { zeron, serve, emit, held, exclusive, tell_changed, controller? }

local M = {}

local C = require("./imgcodec")
local O = require("./imgops")

local OPS = { cutout = true, replace = true, vectorize = true }
M.KINDS = {
	["remove-background"] = "cutout",
	["replace-background"] = "replace",
	["vectorize-image"] = "vectorize",
}
local LABEL = { cutout = "Remove background", replace = "Replace background", vectorize = "Vectorize image" }
local PREVIEW_SIDE = 720
local QUEUE_MAX = 32
local KEEP = 900 -- seconds a finished job stays visible
local GEN_TIMEOUT = 600 -- seconds a backdrop may take before the edit gives up

local function lazy(deps)
	deps = deps or {}
	return {
		Designs = deps.Designs or require("./designs"),
		Edit = deps.Edit or require("./edit"),
		Images = deps.Images or require("./images"),
		U = deps.U or require("./util"),
		Svg = deps.Svg or require("./svg"),
		Resolve = deps.Resolve or require("./resolve"),
		svgTarget = deps.svgTarget or require("./svg_target"),
	}
end

-- The visible image paint of a fill (the file format: the last image in a list).
function M.image_paint(fill: any): (any, number?)
	if type(fill) ~= "table" then
		return nil, nil
	end
	if fill.type == "image" then
		return fill, nil
	end
	local found, at = nil, nil
	for i, p in fill do
		if type(p) == "table" and p.type == "image" then
			found, at = p, i
		end
	end
	return found, at
end

-- The fill with that image paint's url replaced.
function M.with_url(fill: any, U: any, url: string): any
	local copy = U.deep_copy(fill)
	if copy.type == "image" then
		copy.url = url
		return copy
	end
	local _, at = M.image_paint(copy)
	copy[at].url = url
	return copy
end

local function clean_params(op: string, p: any): any
	p = if type(p) == "table" then p else {}
	local out = {}
	if op == "cutout" or op == "replace" then
		out.tolerance = O.num(p.tolerance, 1, 100, 25)
		out.feather = O.num(p.feather, 0, 40, 1)
		out.edge = O.num(p.edge, -10, 10, 0)
		out.cleanup = O.num(p.cleanup, 0, 5, 0.15)
		out.contiguous = p.contiguous ~= false
		out.decontaminate = p.decontaminate ~= false
		if type(p.strokes) == "table" then
			local list = {}
			for i, s in p.strokes do
				if i > 200 then
					break
				end
				if type(s) == "table" and type(s.pts) == "table" then
					local pts = {}
					for j, v in s.pts do
						if j > 4000 then
							break
						end
						pts[j] = O.num(v, -1, 2, 0)
					end
					table.insert(list, { mode = if s.mode == "erase" then "erase" else "keep", r = O.num(s.r, 1, 400, 24), pts = pts })
				end
			end
			out.strokes = list
		end
	end
	if op == "replace" then
		out.provider = if p.provider == "color" or p.provider == "image" or p.provider == "agent" then p.provider else "local"
		if type(p.color) == "string" and string.match(p.color, "^#%x%x%x%x%x%x") then
			out.color = string.sub(p.color, 1, 7)
		end
		if type(p.backgroundKey) == "string" then
			out.backgroundKey = (string.gsub(p.backgroundKey, "^img:", ""))
		end
		if type(p.prompt) == "string" then
			out.prompt = string.sub(p.prompt, 1, 1000)
		end
		if type(p.model) == "string" and string.find(p.model, "%S") then
			out.model = string.sub(p.model, 1, 120)
		end
	end
	if op == "vectorize" then
		out.colors = math.floor(O.num(p.colors, 2, 24, 6))
		out.detail = math.floor(O.num(p.detail, 1, 10, 6))
		out.smooth = O.num(p.smooth, 0, 10, 5)
		out.background = if p.background == "keep" or p.background == "drop" then p.background else "auto"
		out.placement = if p.placement == "beside" or p.placement == "into" then p.placement else "replace"
		if type(p.target) == "string" then
			out.target = p.target
		end
	end
	return out
end
M.clean_params = clean_params

function M.install(env: any, deps: any?): any
	local z = env.zeron
	local D = lazy(deps)
	local Designs, Edit, Images, U = D.Designs, D.Edit, D.Images, D.U
	local exclusive, tell_changed, emit = env.exclusive, env.tell_changed, env.emit
	local now: () -> number = if type(z.test_clock) == "function" then z.test_clock else os.time
	local E = {}
	M.instance = E

	C.yield = function()
		z.sleep(0):await()
	end

	local ready = false
	local function schema()
		if not ready then
			ready = true
			z.db.exec([[CREATE TABLE IF NOT EXISTS image_edits (key TEXT PRIMARY KEY, source TEXT, op TEXT, params TEXT, at INTEGER)]]):await()
		end
	end

	local function lineage(key: string): any?
		schema()
		local r = z.db.query("SELECT key, source, op, params, at FROM image_edits WHERE key = ?", { key }):await()[1]
		if not r then
			return nil
		end
		local ok, p = pcall(z.json.decode, r.params or "{}")
		return { key = r.key, source = r.source, op = r.op, params = if ok then p else {}, at = r.at }
	end
	E.lineage = lineage

	local function original(key: string): string
		local seen = {}
		local k = key
		for _ = 1, 64 do
			if seen[k] then
				break
			end
			seen[k] = true
			local l = lineage(k)
			if not l or type(l.source) ~= "string" then
				break
			end
			k = l.source
		end
		return k
	end
	E.original = original

	local function record(key: string, source: string, op: string, params: any)
		schema()
		if key == source then
			return
		end
		local p = table.clone(params)
		p.strokes = if p.strokes then #p.strokes else nil
		z.db.exec("INSERT OR REPLACE INTO image_edits (key, source, op, params, at) VALUES (?, ?, ?, ?, ?)",
			{ key, source, op, z.json.encode(p), now() }):await()
	end

	-- The key of a layer's image, with the paint and fill.
	local function source_of(d: any, draft: any, layer: string): (any?, string?)
		local f = draft:find(layer)
		if not f then
			return nil, "The layer no longer exists"
		end
		local node = f.node
		local p = f
		while p do
			if p.node.locked then
				return nil, "The layer or its parent is locked"
			end
			p = if p.parent then draft:find(p.parent.id) else nil
		end
		local paint = M.image_paint(node.fill)
		if not paint or type(paint.url) ~= "string" then
			return nil, "This layer has no image fill"
		end
		local links = Images.links(d.did)
		local img = links[paint.url]
		if type(img) ~= "string" then
			if string.sub(paint.url, 1, 6) == "media:" then
				img = "img:" .. string.sub(paint.url, 7)
			else
				return nil, "This image isn't stored in the design yet"
			end
		end
		local key = string.gsub(img, "^img:", "")
		return { node = node, paint = paint, key = key, url = paint.url, fill = U.deep_copy(node.fill), parent = f.parent and f.parent.id, index = f.index }
	end
	E.source_of = source_of

	-- decoded pictures, one at a time (plus a preview copy)
	local cache = { key = nil, img = nil, small = nil }
	local function picture(key: string): any
		if cache.key == key then
			return cache.img
		end
		local row = Images.get(key)
		if not row then
			C.fail("The image is missing from this device")
		end
		if row.mime == "image/gif" then
			C.fail("Animated GIFs can't be edited locally. Use a PNG or JPEG.")
		end
		local img = C.decode(C.decode64(row.base64))
		cache.key, cache.img, cache.small = key, img, nil
		return img
	end
	local function small(key: string): any
		local img = picture(key)
		if not cache.small then
			local k = math.min(1, PREVIEW_SIDE / math.max(img.w, img.h))
			cache.small = if k < 1 then O.cover(img, math.max(1, math.floor(img.w * k + 0.5)), math.max(1, math.floor(img.h * k + 0.5))) else img
		end
		return cache.small
	end

	local function store(img: any): any
		local png = C.encode_png(img)
		return Images.put(C.encode64(png))
	end

	-- What a Luau-decoded picture says about its size: processed at w x h of
	-- source_w x source_h (the codec reduces past 4.2 MP).
	-- (the codec's `scale` is the whole factor it divided by; answers give the
	-- fraction kept, as the native path does)
	local function sized(img: any): any
		local f = img.scale or 1
		return { w = img.w, h = img.h, scale = 1 / f,
			source_w = img.source_w or img.w * f, source_h = img.source_h or img.h * f }
	end

	-- ── native pictures: zeron.image, off the service's thread ─────────
	local native: boolean? = if deps and deps.native ~= nil then deps.native else nil
	local function has_native(): boolean
		if native == nil then
			native = false
			if type(z.image) == "function" then
				local ok, r = pcall(function()
					return z.image({ action = "ping" }):await()
				end)
				native = ok and type(r) == "table" and type(r.version) == "number"
			end
		end
		return native == true
	end
	E.has_native = has_native
	local function nat(args: any): any
		return z.image(args):await()
	end
	local ncache = { key = nil, pic = nil, small = nil }
	local function nrelease(pic: any?)
		if pic and pic.token then
			pcall(nat, { action = "release", token = pic.token })
		end
	end
	local function nforget()
		local pic, sm = ncache.pic, ncache.small
		ncache.key, ncache.pic, ncache.small = nil, nil, nil
		if sm and sm ~= pic then
			nrelease(sm)
		end
		nrelease(pic)
	end
	local function ndecode(base64: string): any
		return nat({ action = "decode", base64 = base64 })
	end
	local function npicture(key: string): any
		if ncache.key == key and ncache.pic then
			return ncache.pic
		end
		local row = Images.get(key)
		if not row then
			C.fail("The image is missing from this device")
		end
		local pic = ndecode(row.base64)
		nforget()
		ncache.key, ncache.pic = key, pic
		return pic
	end
	local function nsmall(key: string): any
		local pic = npicture(key)
		if not ncache.small then
			if math.max(pic.w, pic.h) > PREVIEW_SIDE then
				local r = nat({ action = "resize", token = pic.token, max_side = PREVIEW_SIDE })
				ncache.small = { token = r.token, w = r.w, h = r.h }
			else
				ncache.small = pic
			end
		end
		return ncache.small
	end
	local function nmask(pic: any, params: any): any
		local gr = nat({ action = "grid", token = pic.token, side = O.GRID })
		return O.mask({ w = pic.w, h = pic.h }, params, gr)
	end
	-- The backdrop of a replacement: { color } or a decoded picture (`temp`
	-- is released by the caller).
	local function nover(params: any, background: string?): (any, any?)
		if background then
			local pic = ndecode(background)
			return { token = pic.token }, pic
		elseif params.provider == "image" and params.backgroundKey then
			local row = Images.get(params.backgroundKey)
			if not row then
				C.fail("The background image is missing")
			end
			local pic = ndecode(row.base64)
			return { token = pic.token }, pic
		end
		return { color = params.color or "#ffffff" }, nil
	end
	local function napply(pic: any, mask: any, over: any?): any
		return nat({ action = "apply", token = pic.token, mask = O.wire(mask), over = over })
	end

	local function is_linked(key: string): boolean
		local r = z.db.query("SELECT 1 AS x FROM image_links WHERE key = ? LIMIT 1", { key }):await()
		return r[1] ~= nil
	end
	-- previews are throwaway pictures: the last one per layer is dropped
	-- when the next arrives, unless something links it by then
	local previews = {}
	local function forget_preview(slot: string)
		local key = previews[slot]
		previews[slot] = nil
		if key and not is_linked(key) then
			pcall(function()
				schema()
				local used = z.db.query("SELECT 1 AS x FROM image_edits WHERE key = ? OR source = ? LIMIT 1", { key, key }):await()
				if not used[1] then
					z.db.exec("DELETE FROM images WHERE key = ?", { key }):await()
				end
			end)
		end
	end

	-- ── jobs ─────────────────────────────────────────────────────────────
	local jobs = {} -- ticket -> job
	local order = {}
	local serial = 0
	local running = false

	local function public(job: any): any
		return {
			ticket = job.ticket, did = job.did, layer = job.layer, op = job.op, kind = job.kind,
			status = job.status, progress = job.progress, error = job.error, target = job.target,
			version = job.version, key = job.key, layers = job.layers, warnings = job.warnings,
			tool = job.tool, reason = job.reason, generation = job.gen_ticket, retry_of = job.retry_of,
			w = job.w, h = job.h, scale = job.scale, source_w = job.source_w, source_h = job.source_h,
		}
	end

	local function changed(job: any)
		pcall(emit, "imgedit", public(job))
	end

	local function finish(job: any, status: string, fields: any?)
		if job.final then
			return
		end
		job.final = true
		job.status = status
		job.done = now()
		job.progress = nil
		for k, v in fields or {} do
			job[k] = v
		end
		job.background = nil
		changed(job)
	end

	local function sweep()
		local t = now()
		for i = #order, 1, -1 do
			local job = jobs[order[i]]
			if job and job.final and t - job.done > KEEP then
				jobs[order[i]] = nil
				table.remove(order, i)
			end
		end
	end

	local function stage(job: any, text: string)
		job.progress = text
		changed(job)
	end

	-- Under the lock: is the captured layer and fill still there?
	local function current(job: any): (any?, any?, any?)
		if not Designs.exists(job.did) then
			return nil, nil, "The design was deleted"
		end
		local d = Designs.get(job.did)
		local draft = Edit.draft(d)
		local src, why = source_of(d, draft, job.layer)
		if not src then
			return nil, nil, why
		end
		if not U.equal(src.fill, job.fill) then
			return nil, nil, "The layer changed while the image was processed. Run it again on the current image."
		end
		return d, draft, src
	end

	local function commit(d: any, draft: any, label: string, by: string, chat: string?): any
		draft:finish()
		local c = Designs.commit(d, label, by, chat)
		if c and tell_changed then
			pcall(tell_changed, d, c, by, label, chat)
		end
		return c
	end

	local function apply_stored(job: any, stored: any, size: any): any
		record(stored.key, job.key, job.op, job.params)
		return exclusive(job.did, function()
			local d, draft, src = current(job)
			if not d then
				return finish(job, "conflict", { error = src, key = stored.key })
			end
			local url = "media:" .. stored.key
			Images.link(d.did, url, stored.key)
			local ok, e = pcall(function()
				draft:update(job.layer, { fill = M.with_url(src.fill, U, url) })
				commit(d, draft, LABEL[job.op], job.by, job.chat)
			end)
			if not ok then
				pcall(Designs.rollback, d)
				return finish(job, "failed", { error = "Couldn't apply the image: " .. C.message(e) })
			end
			finish(job, "completed", { key = stored.key, version = d.version, target = job.layer, w = size.w, h = size.h,
				scale = size.scale, source_w = size.source_w, source_h = size.source_h })
		end)
	end
	local function apply_fill(job: any, img: any): any
		return apply_stored(job, store(img), sized(img))
	end

	local function vector_svg(trace: any, w: number, h: number): string
		return (string.gsub(trace.svg, '^<svg[^>]*>', string.format(
			'<svg xmlns="http://www.w3.org/2000/svg" width="%s" height="%s" viewBox="0 0 %d %d">',
			tostring(w), tostring(h), trace.w, trace.h), 1))
	end

	local function apply_vector(job: any, trace: any): any
		return exclusive(job.did, function()
			local d, draft, src = current(job)
			if not d then
				return finish(job, "conflict", { error = src })
			end
			local p = job.params
			if p.placement == "into" and p.target then
				local res = D.svgTarget(d, { target = p.target, expectedVersion = d.version, svg = trace.svg,
					name = tostring(src.node.name or "Image") .. " vector" }, job.chat, tell_changed,
					{ Edit = Edit, Designs = Designs, Svg = D.Svg })
				if res.error then
					return finish(job, "failed", { error = res.error })
				end
				return finish(job, "completed", { version = res.version, target = res.id, layers = #trace.layers, warnings = res.warnings })
			end
			local node = src.node
			local w, h = node.width, node.height
			if type(w) ~= "number" or type(h) ~= "number" then
				local okl, roots = pcall(draft.laid_out, draft, job.layer)
				if okl then
					D.Resolve.walk(roots, function(n)
						if n.id == job.layer and n.__box then
							w, h = n.__box.w, n.__box.h
						end
						return true
					end)
				end
			end
			if type(w) ~= "number" or type(h) ~= "number" or w <= 0 or h <= 0 then
				w, h = trace.w, trace.h
			end
			-- (an image shown with "contain" keeps its aspect inside the box)
			local x, y = node.x or 0, node.y or 0
			if src.paint.mode == "contain" then
				local k = math.min(w / trace.w, h / trace.h)
				local fw, fh = trace.w * k, trace.h * k
				x, y, w, h = x + (w - fw) / 2, y + (h - fh) / 2, fw, fh
			end
			if p.placement == "beside" then
				x += w + 40
			end
			local name = tostring(node.name or "Image") .. " vector"
			local doc, warns = D.Svg.fromSvg(vector_svg(trace, w, h), { name = name, x = x, y = y })
			local top = doc and doc.children and doc.children[1]
			if not top then
				return finish(job, "failed", { error = (warns and warns[1]) or "The trace couldn't be converted" })
			end
			top.name = name
			local f = draft:find(job.layer)
			local parent = f.parent
			if parent and (parent.layout == "horizontal" or parent.layout == "vertical") then
				top.absolute = true
			end
			local ok, e = pcall(function()
				local id = draft:insert(parent and parent.id, top)
				pcall(draft.move, draft, id, parent and parent.id, (f.index or 0) + 1)
				if p.placement ~= "beside" then
					draft:update(job.layer, { enabled = false })
				end
				job.made = id
				local vec = Designs.kv_get("imgedit:vec:" .. d.did) or {}
				vec[id] = { source = job.layer, hid = p.placement ~= "beside", key = job.key }
				Designs.kv_set("imgedit:vec:" .. d.did, vec)
				commit(d, draft, LABEL.vectorize, job.by, job.chat)
			end)
			if not ok then
				pcall(Designs.rollback, d)
				return finish(job, "failed", { error = "Couldn't add the vector: " .. C.message(e) })
			end
			finish(job, "completed", { version = d.version, target = job.made, layers = #trace.layers,
				warnings = if #trace.warnings > 0 then trace.warnings else nil })
		end)
	end

	-- Native: the engine decodes, applies the mask at full size and writes
	-- the PNG; this VM only works out the mask (or trace) on a small grid.
	local function run_native(job: any)
		local pic = npicture(job.key)
		job.native = pic.token
		local size = { w = pic.w, h = pic.h, scale = pic.scale or 1, source_w = pic.source_w or pic.w, source_h = pic.source_h or pic.h }
		if job.cancelled then
			return finish(job, "cancelled")
		end
		if job.op == "vectorize" then
			stage(job, "Tracing")
			local gr = nat({ action = "grid", token = pic.token, side = O.trace_side(job.params) })
			local trace = O.trace({ w = pic.w, h = pic.h }, job.params, gr)
			if job.cancelled then
				return finish(job, "cancelled")
			end
			return apply_vector(job, trace)
		end
		stage(job, "Removing background")
		local mask = nmask(pic, job.params)
		if job.cancelled then
			return finish(job, "cancelled")
		end
		local over, temp = nil, nil
		if job.op == "replace" then
			stage(job, "Composing")
			over, temp = nover(job.params, job.background)
		end
		local okp, res = pcall(napply, pic, mask, over)
		nrelease(temp)
		if not okp then
			if job.cancelled then
				return finish(job, "cancelled")
			end
			error(res, 0)
		end
		if job.cancelled then
			return finish(job, "cancelled")
		end
		stage(job, "Saving")
		return apply_stored(job, Images.put(res.base64), size)
	end

	local function run(job: any)
		if has_native() then
			local ok, e = pcall(run_native, job)
			if job.cancelled and job.native and ncache.pic and ncache.pic.token == job.native then
				-- (a cancelled picture can't be used again: decode afresh next time)
				nforget()
			end
			if not ok then
				error(e, 0)
			end
			return
		end
		local img = picture(job.key)
		if job.cancelled then
			return finish(job, "cancelled")
		end
		if job.op == "cutout" then
			stage(job, "Removing background")
			local out = O.cutout(img, job.params)
			if job.cancelled then
				return finish(job, "cancelled")
			end
			stage(job, "Saving")
			return apply_fill(job, out)
		elseif job.op == "replace" then
			local p = job.params
			stage(job, "Removing background")
			local mask = O.mask(img, p)
			if job.cancelled then
				return finish(job, "cancelled")
			end
			stage(job, "Composing")
			local bg
			if job.background then
				bg = O.cover(C.decode(C.decode64(job.background)), img.w, img.h)
			elseif p.provider == "image" and p.backgroundKey then
				local row = Images.get(p.backgroundKey)
				if not row then
					C.fail("The background image is missing")
				end
				bg = O.cover(C.decode(C.decode64(row.base64)), img.w, img.h)
			else
				bg = O.solid(img.w, img.h, p.color or "#ffffff")
			end
			local out = O.composite(img, mask, bg)
			if job.cancelled then
				return finish(job, "cancelled")
			end
			stage(job, "Saving")
			return apply_fill(job, out)
		elseif job.op == "vectorize" then
			stage(job, "Tracing")
			local trace = O.trace(img, job.params)
			if job.cancelled then
				return finish(job, "cancelled")
			end
			return apply_vector(job, trace)
		end
	end

	local function pump()
		if running then
			return
		end
		running = true
		local function loop()
			while true do
				local job = nil
				for _, t in order do
					local j = jobs[t]
					if j and j.status == "queued" then
						job = j
						break
					end
				end
				if not job then
					break
				end
				job.status = "processing"
				changed(job)
				local ok, e = pcall(run, job)
				if not ok then
					finish(job, "failed", { error = C.message(e) })
				elseif not job.final then
					finish(job, "failed", { error = "The edit stopped before it finished" })
				end
			end
			running = false
			sweep()
		end
		if type(z.task) == "function" then
			z.task(function()
				local ok = pcall(loop)
				if not ok then
					running = false
				end
			end)
		else
			loop()
		end
	end
	E.pump = pump

	local function size_for(img_w: number, img_h: number): (number, number)
		local k = math.min(2048 / math.max(img_w, img_h), math.max(1, 256 / math.min(img_w, img_h)))
		local w = math.clamp(math.floor(img_w * k / 8 + 0.5) * 8, 256, 2048)
		local h = math.clamp(math.floor(img_h * k / 8 + 0.5) * 8, 256, 2048)
		return w, h
	end

	-- A backdrop from the configured local image generator, then queued.
	local function generate_background(job: any)
		local controller = env.controller and env.controller()
		local p = job.params
		if not controller then
			finish(job, "failed", { error = "Image generation is not available" })
			return
		end
		local info = Images.get(job.key)
		local w, h = size_for(info and info.w or 1024, info and info.h or 1024)
		local state = controller.state()
		if not state.localImage then
			job.status, job.tool = "needs_agent", "design_image_edit"
			job.reason = "No local image model is set up. Supply the background with design_image_edit action=background, or pick a colour or an image."
			changed(job)
			return
		end
		local ask = { did = job.did, kind = "image", prompt = p.prompt, width = w, height = h, provider = p.model }
		local function delivered(bytes: any): any
			-- (a late answer, after this edit was cancelled, failed or timed out, is dropped)
			if job.final or job.gen_done then
				return { status = "failed", error = if job.status == "cancelled" then "The edit was cancelled" else "The edit had already ended" }
			end
			job.gen_done = true
			if type(bytes) ~= "string" or #bytes < 32 then
				finish(job, "failed", { error = "The image model sent no picture" })
				return { status = "failed", error = "No picture" }
			end
			job.background = bytes
			job.status = "queued"
			changed(job)
			pump()
			return { status = "completed" }
		end
		local function ended(snapshot: any)
			-- the backdrop ended without a picture: failed (provider, queue wait,
			-- worker gone) or cancelled; said once
			if job.final or job.gen_done then
				return
			end
			job.gen_done = true
			local st = type(snapshot) == "table" and snapshot.status or "failed"
			if st == "cancelled" then
				finish(job, "cancelled", { error = snapshot.error })
			else
				finish(job, "failed", { error = (type(snapshot) == "table" and snapshot.error) or "The background couldn't be generated" })
			end
		end
		local okq, reply = pcall(controller.enqueue, ask, delivered, ended)
		if not okq or type(reply) ~= "table" or not reply.ticket then
			finish(job, "failed", { error = (okq and type(reply) == "table" and reply.error) or "Couldn't start the image model" })
			return
		end
		job.gen_ticket = reply.ticket
		job.gen_started = now()
		job.status = "generating"
		stage(job, "Generating background")
	end

	-- A backdrop that never arrives (no callback within GEN_TIMEOUT) ends the
	-- edit, once, and the generation is cancelled.
	local function expire()
		local t = now()
		for _, ticket in order do
			local job = jobs[ticket]
			if job and not job.final and job.status == "generating" and job.gen_started and t - job.gen_started > GEN_TIMEOUT then
				job.gen_done = true
				local controller = env.controller and env.controller()
				if controller and type(controller.cancel) == "function" and job.gen_ticket then
					pcall(controller.cancel, job.gen_ticket)
				end
				finish(job, "failed", { error = "The image model took too long. Retry, or pick a colour or an image." })
			end
		end
	end
	E.expire = expire

	-- Queue one job; returns its public state (or { error }).
	function E.enqueue(args: any): any
		local op = args.op
		if not OPS[op] then
			return { error = "Unknown image edit" }
		end
		if type(args.did) ~= "string" or not Designs.exists(args.did) then
			return { error = "Design not found" }
		end
		if type(args.layer) ~= "string" then
			return { error = "Supply the layer to edit" }
		end
		local active = 0
		for _, j in jobs do
			if not j.final then
				active += 1
			end
		end
		if active >= QUEUE_MAX then
			return { error = "Too many image edits are waiting. Try again when some finish." }
		end
		local d = Designs.get(args.did)
		if type(args.expectedVersion) == "number" and args.expectedVersion ~= d.version then
			return { error = "Design changed. Re-read it before editing.", version = d.version }
		end
		local draft = Edit.draft(d)
		local src, why = source_of(d, draft, args.layer)
		if not src then
			return { error = why, layer = args.layer }
		end
		local params = clean_params(op, args.params)
		if op == "replace" then
			if params.provider == "local" and not (type(params.prompt) == "string" and string.find(params.prompt, "%S")) then
				return { error = "Describe the new background" }
			end
			if params.provider == "color" and not params.color then
				return { error = "Pick a background colour" }
			end
			if params.provider == "image" and not params.backgroundKey then
				return { error = "Pick a background image" }
			end
		end
		serial += 1
		local job = {
			ticket = string.format("ie%d-%d", serial, now()), did = d.did, layer = args.layer, op = op, kind = args.kind,
			params = params, key = src.key, fill = src.fill, version = d.version, status = "queued",
			by = if args.by == "agent" then "agent" else "person", chat = args.chat, created = now(),
			retry_of = args.retry_of,
		}
		jobs[job.ticket] = job
		table.insert(order, job.ticket)
		if op == "replace" and params.provider == "local" then
			generate_background(job)
		elseif op == "replace" and params.provider == "agent" then
			job.status, job.tool = "needs_agent", "design_image_edit"
			job.reason = "Supply the background image with design_image_edit action=background"
			changed(job)
		else
			changed(job)
			pump()
		end
		return public(job)
	end

	-- The same edit again on the layer's current image: for a failed,
	-- cancelled or conflicting one. A new ticket; the old one stays as it ended.
	function E.retry(ticket: string, by: string?): any
		local job = jobs[ticket]
		if not job then
			return { error = "No such image edit, or it finished long ago" }
		end
		if not job.final or job.status == "completed" then
			return { error = "Only a failed, cancelled or conflicting edit can be retried", status = job.status }
		end
		return E.enqueue({ op = job.op, did = job.did, layer = job.layer, params = job.params, kind = job.kind,
			by = by or job.by, chat = job.chat, retry_of = job.ticket })
	end

	function E.status(ticket: string): any
		expire()
		local job = jobs[ticket]
		if not job then
			return { ticket = ticket, status = "unknown", error = "No such image edit, or it finished long ago" }
		end
		return public(job)
	end

	function E.list(did: string?): { any }
		expire()
		local out = {}
		for _, t in order do
			local j = jobs[t]
			if j and (did == nil or j.did == did) then
				table.insert(out, public(j))
			end
		end
		return out
	end

	function E.cancel(ticket: string): any
		local job = jobs[ticket]
		if not job then
			return { error = "No such image edit" }
		end
		if job.final then
			return public(job)
		end
		job.cancelled = true
		if job.native and job.status == "processing" then
			-- the engine's pass stops at its next rows; the job ends when it returns
			pcall(z.image, { action = "cancel", token = job.native })
		end
		if job.gen_ticket and env.controller then
			local controller = env.controller()
			if controller and type(controller.cancel) == "function" then
				pcall(controller.cancel, job.gen_ticket)
			end
		end
		if job.status ~= "processing" then
			finish(job, "cancelled")
		end
		return public(job)
	end

	-- An agent's (or person's) own background for a waiting replace job.
	function E.background(ticket: string, base64: string): any
		local job = jobs[ticket]
		if not job or job.final then
			return { error = "No waiting background replacement with that ticket" }
		end
		if job.status ~= "needs_agent" and job.status ~= "generating" then
			return { error = "This edit isn't waiting for a background" }
		end
		if type(base64) ~= "string" or #base64 < 32 then
			return { error = "Supply the background as PNG or JPEG base64" }
		end
		local okb, bytes = pcall(C.decode64, base64)
		local kind = okb and C.sniff(bytes)
		if kind ~= "png" and kind ~= "jpeg" then
			return { error = "The background must be a PNG or JPEG" }
		end
		job.background = base64
		job.status = "queued"
		job.tool, job.reason = nil, nil
		changed(job)
		pump()
		return public(job)
	end

	-- Back to the original picture (cutouts and replacements) or the raster
	-- (vectors). One undo step for the whole selection.
	function E.restore(did: string, ids: { string }, by: string?, chat: string?): any
		return exclusive(did, function()
			if not Designs.exists(did) then
				return { error = "Design not found" }
			end
			local d = Designs.get(did)
			local draft = Edit.draft(d)
			local vec = Designs.kv_get("imgedit:vec:" .. did) or {}
			local done, skipped = {}, {}
			local vec_changed = false
			for _, id in ids do
				local v = vec[id]
				if v and draft:find(id) then
					if draft:find(v.source) then
						draft:update(v.source, { enabled = true })
					end
					draft:delete({ id })
					vec[id] = nil
					vec_changed = true
					table.insert(done, id)
					continue
				end
				local src, why = source_of(d, draft, id)
				if not src then
					table.insert(skipped, { id = id, error = why })
					continue
				end
				local root = original(src.key)
				if root == src.key then
					table.insert(skipped, { id = id, error = "Already the original image" })
					continue
				end
				local url = "media:" .. root
				Images.link(did, url, root)
				draft:update(id, { fill = M.with_url(src.fill, U, url) })
				table.insert(done, id)
			end
			if #done == 0 then
				return { error = if skipped[1] then skipped[1].error else "Nothing to restore", skipped = skipped }
			end
			local ok, e = pcall(commit, d, draft, "Restore original image", by or "person", chat)
			if not ok then
				pcall(Designs.rollback, d)
				return { error = C.message(e) }
			end
			if vec_changed then
				Designs.kv_set("imgedit:vec:" .. did, vec)
			end
			return { version = d.version, restored = done, skipped = if #skipped > 0 then skipped else nil }
		end)
	end

	-- size and type without reading the picture's bytes
	local function meta(key: string): any?
		local okq, rows = pcall(function()
			return z.db.query("SELECT key, mime, w, h FROM images WHERE key = ?", { key }):await()
		end)
		if okq and type(rows) == "table" then
			return rows[1]
		end
		return Images.get(key)
	end

	-- Image facts for the inspector.
	function E.info(did: string, ids: { string }): any
		local d = Designs.get(did)
		local draft = Edit.draft(d)
		local vec = Designs.kv_get("imgedit:vec:" .. did) or {}
		local out = {}
		for _, id in ids do
			local row = { id = id }
			local src, why = source_of(d, draft, id)
			if src then
				local m = meta(src.key)
				row.key, row.url = src.key, src.url
				row.w, row.h, row.mime = m and m.w, m and m.h, m and m.mime
				local l = lineage(src.key)
				if l then
					row.op, row.source = l.op, l.source
					row.original = original(src.key)
				end
				local nat_ok = has_native()
				row.editable = m ~= nil and (m.mime == "image/png" or m.mime == "image/jpeg"
					or (nat_ok and (m.mime == "image/webp" or m.mime == "image/gif")))
				if m and not row.editable then
					row.why = if m.mime == "image/webp" then "Convert WebP to PNG to edit it" else "Animated GIFs can't be edited"
				end
				-- what Apply will produce: the native path keeps up to 48 MP, Luau 4.2 MP
				if m and type(m.w) == "number" and type(m.h) == "number" and m.w > 0 and m.h > 0 then
					local cap = if nat_ok then 48000000 else 2048 * 2048
					local px = m.w * m.h
					if px > cap then
						local f = if nat_ok then math.sqrt(cap / px) else 1 / 2 ^ math.ceil(math.log(px / cap, 4))
						row.apply_w, row.apply_h = math.max(1, math.floor(m.w * f)), math.max(1, math.floor(m.h * f))
					else
						row.apply_w, row.apply_h = m.w, m.h
					end
				end
			else
				row.why = why
			end
			if vec[id] then
				row.vector = true
				row.source_layer = vec[id].source
			end
			table.insert(out, row)
		end
		local controller = env.controller and env.controller()
		local localImage = false
		local providers = {}
		if controller then
			local ok, st = pcall(controller.state)
			localImage = ok and type(st) == "table" and st.localImage == true
			local okp, list = pcall(function()
				return if type(controller.providers) == "function" then controller.providers() else (ok and st.providers)
			end)
			for _, pr in (okp and type(list) == "table") and list or {} do
				if type(pr) == "table" and pr.kind == "image" and type(pr.id) == "string" then
					table.insert(providers, { id = pr.id, label = pr.label or pr.id, hint = pr.hint })
				end
			end
		end
		return { did = did, version = d.version, layers = out, localImage = localImage, providers = providers,
			native = has_native(), jobs = E.list(did) }
	end

	-- A quick look at the result at preview size (nothing in the design changes).
	function E.preview(args: any): any
		local op = args.op
		if not OPS[op] then
			return { error = "Unknown image edit" }
		end
		local key = args.key
		if type(key) ~= "string" then
			if type(args.did) ~= "string" or type(args.layer) ~= "string" or not Designs.exists(args.did) then
				return { error = "Supply did and layer" }
			end
			local d = Designs.get(args.did)
			local src, why = source_of(d, Edit.draft(d), args.layer)
			if not src then
				return { error = why }
			end
			key = src.key
		end
		key = string.gsub(key, "^img:", "")
		local params = clean_params(op, args.params)
		local function keep_preview(stored: any)
			local slot = tostring(args.did) .. "|" .. tostring(args.layer or key)
			if previews[slot] ~= stored.key then
				forget_preview(slot)
				previews[slot] = stored.key
			end
		end
		local function vector_answer(tr: any, size: any): any
			local layers = {}
			for _, l in tr.layers do
				table.insert(layers, { color = l.color, d = l.d })
			end
			return { op = op, w = tr.w, h = tr.h, layers = layers, points = tr.points, dropped = tr.dropped, warnings = tr.warnings,
				apply_w = size.w, apply_h = size.h, source_w = size.source_w, source_h = size.source_h, scale = size.scale }
		end
		local ok, res = pcall(function()
			if has_native() then
				local pic = npicture(key)
				local size = { w = pic.w, h = pic.h, scale = pic.scale or 1, source_w = pic.source_w or pic.w, source_h = pic.source_h or pic.h }
				local sm = nsmall(key)
				if op == "vectorize" then
					local gr = nat({ action = "grid", token = sm.token, side = O.trace_side(params) })
					return vector_answer(O.trace({ w = sm.w, h = sm.h }, params, gr), size)
				end
				local mask = nmask(sm, params)
				local over, temp = nil, nil
				if op == "replace" then
					if params.provider == "image" and params.backgroundKey and Images.get(params.backgroundKey) then
						over, temp = nover(params, nil)
					else
						over = { color = if params.provider == "color" and params.color then params.color else (params.color or "#d4d4d8") }
					end
				end
				local okp, out = pcall(napply, sm, mask, over)
				nrelease(temp)
				if not okp then
					error(out, 0)
				end
				local stored = Images.put(out.base64)
				keep_preview(stored)
				return { op = op, key = stored.key, w = out.w, h = out.h, coverage = mask.coverage, transparent = mask.transparent,
					warnings = mask.warnings, apply_w = size.w, apply_h = size.h, source_w = size.source_w, source_h = size.source_h,
					scale = size.scale, native = true }
			end
			local size = sized(picture(key))
			local img = small(key)
			if op == "vectorize" then
				return vector_answer(O.trace(img, params), size)
			end
			local out, mask
			if op == "cutout" then
				out, mask = O.cutout(img, params)
			else
				mask = O.mask(img, params)
				local bg
				if params.provider == "image" and params.backgroundKey then
					local row = Images.get(params.backgroundKey)
					bg = if row then O.cover(C.decode(C.decode64(row.base64)), img.w, img.h) else O.solid(img.w, img.h, "#ffffff")
				else
					bg = O.solid(img.w, img.h, params.color or "#d4d4d8")
				end
				out = O.composite(img, mask, bg)
			end
			local stored = store(out)
			keep_preview(stored)
			return { op = op, key = stored.key, w = out.w, h = out.h, coverage = mask.coverage,
				transparent = mask.transparent, warnings = mask.warnings, apply_w = size.w, apply_h = size.h,
				source_w = size.source_w, source_h = size.source_h, scale = size.scale }
		end)
		if not ok then
			return { error = C.message(res) }
		end
		return res
	end

	function E.drop_preview(did: string?, layer: string?)
		forget_preview(tostring(did) .. "|" .. tostring(layer))
	end

	-- design_execute's Generate(layer, input, "remove-background" | ...)
	function E.submit(d: any, draft: any, chat: string?): { any }
		local out = {}
		for _, r in draft.imageEdits or {} do
			local res = E.enqueue({ did = d.did, layer = r.layer, op = r.op, kind = r.kind, params = r.params, by = "agent", chat = chat })
			res.layer = res.layer or r.layer
			res.kind = r.kind
			table.insert(out, res)
		end
		return out
	end

	return E
end

-- (service.luau) design_execute's hook, once installed.
function M.submit(d: any, draft: any, chat: string?): { any }
	if not M.instance then
		local out = {}
		for _, r in draft.imageEdits or {} do
			table.insert(out, { layer = r.layer, kind = r.kind, status = "failed", error = "Image editing is not available" })
		end
		return out
	end
	return M.instance.submit(d, draft, chat)
end

-- Generate(...) arguments for an image edit, or nil when it's not one.
-- Lab order: Generate(layer, input, kind); the file format order: Generate(kind, layer, input).
function M.parse_generate(a: any, b: any, c: any, opts: any): any?
	local kind, layer, input
	if M.KINDS[c] then
		kind, layer, input = c, a, b
	elseif M.KINDS[a] then
		kind, layer, input = a, b, c
	else
		return nil
	end
	local op = M.KINDS[kind]
	local params = if type(opts) == "table" then table.clone(opts) else {}
	if op == "replace" then
		if type(input) ~= "string" or not string.find(input, "%S") then
			error("replace-background needs a prompt describing the new background", 0)
		end
		params.prompt = input
		params.provider = params.provider or "local"
	elseif op == "vectorize" then
		-- Generate(frame, sourceLayer, "vectorize-image"): trace sourceLayer into frame
		if type(input) == "string" and input ~= "" and input ~= layer then
			params.placement, params.target = "into", layer
			layer = input
		end
	end
	return { layer = layer, kind = kind, op = op, params = params }
end

return M
