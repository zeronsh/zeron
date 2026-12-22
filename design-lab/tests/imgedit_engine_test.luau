--!nonstrict
-- engine/imgedit.luau with the assembled plugin's Edit, Svg, Resolve and
-- svg_target. Run by imgedit_engine_test.py from a scratch copy where this
-- file sits beside engine/ (so requires are "./engine/...").
local MODE = ...
local Mod = require("./engine/imgedit")
local C = require("./engine/imgcodec")
local Edit = require("./engine/edit")
local Svg = require("./engine/svg")
local Resolve = require("./engine/resolve")
local svgTarget = require("./engine/svg_target")
pcall(function()
	require("./engine/text").use(function(s: string, o: any)
		return #s * o.size * 0.56, o.line_height or o.size * 1.2
	end)
end)

local passed, failed = 0, 0
local function test(name: string, fn: () -> ())
	local ok, err = pcall(fn)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function eq(a, b, what)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function ok(v, what)
	if not v then
		error(what or "expected true", 2)
	end
end
local function copy(v)
	if type(v) ~= "table" then
		return v
	end
	local o = {}
	for k, x in v do
		o[k] = copy(x)
	end
	return o
end

-- ── pictures ─────────────────────────────────────────────────────────────
local function scene(w, h, transparent)
	local rows, t = {}, {}
	for y = 0, h - 1 do
		for x = 0, w - 1 do
			local dx, dy = x - w / 2, y - h / 2
			local inside = dx * dx + dy * dy < (math.min(w, h) * 0.3) ^ 2
			local o = x * 4
			if inside then
				t[o + 1], t[o + 2], t[o + 3], t[o + 4] = 200, 30, 40, 255
			else
				t[o + 1], t[o + 2], t[o + 3], t[o + 4] = 230, 228, 222, if transparent then 0 else 255
			end
		end
		rows[y + 1] = C.str(t, 1, w * 4)
	end
	return C.encode64(C.encode_png({ w = w, h = h, rows = rows }))
end
local function logo64()
	local w, h = 80, 80
	local rows, t = {}, {}
	for y = 0, h - 1 do
		for x = 0, w - 1 do
			local o = x * 4
			local inbar = x >= 30 and x < 50 and y >= 10 and y < 70
			if inbar then
				t[o + 1], t[o + 2], t[o + 3] = 20, 40, 120
			else
				t[o + 1], t[o + 2], t[o + 3] = 255, 255, 255
			end
			t[o + 4] = 255
		end
		rows[y + 1] = C.str(t, 1, w * 4)
	end
	return C.encode64(C.encode_png({ w = w, h = h, rows = rows }))
end

-- ── stand-ins ────────────────────────────────────────────────────────────
local clock = 1000
local tasks = {}
local images, links, edits = {}, {}, {}
local nkey = 0
local Images = {}
function Images.put(b64)
	local bytes = C.decode64(b64)
	for k, v in images do
		if v.bytes == bytes then
			return { key = k, w = v.w, h = v.h, mime = v.mime }
		end
	end
	nkey += 1
	local key = "k" .. nkey
	local kind = C.sniff(bytes)
	local w, h = 0, 0
	if kind == "png" then
		w, h = string.unpack(">I4I4", bytes, 17)
	end
	images[key] = { bytes = bytes, b64 = b64, mime = "image/" .. (kind or "png"), w = w, h = h }
	return { key = key, w = w, h = h, mime = images[key].mime }
end
function Images.get(key)
	local v = images[key]
	return v and { key = key, mime = v.mime, w = v.w, h = v.h, base64 = v.b64 }
end
function Images.link(did, url, key)
	links[did .. "|" .. url] = key
end
function Images.links(did)
	local out = {}
	for k, v in links do
		local d, url = string.match(k, "^([^|]*)|(.*)$")
		if d == did then
			out[url] = "img:" .. v
		end
	end
	return out
end
local function done(v)
	return { await = function()
		return v
	end }
end
local db = {}
function db.exec(sql, args)
	if string.find(sql, "INSERT OR REPLACE INTO image_edits", 1, true) then
		edits[args[1]] = { key = args[1], source = args[2], op = args[3], params = args[4], at = args[5] }
	elseif string.find(sql, "DELETE FROM images", 1, true) then
		images[args[1]] = nil
	end
	return done(nil)
end
function db.query(sql, args)
	if string.find(sql, "FROM image_edits WHERE key = ? OR source", 1, true) then
		for _, e in edits do
			if e.key == args[1] or e.source == args[1] then
				return done({ { x = 1 } })
			end
		end
		return done({})
	elseif string.find(sql, "FROM image_edits", 1, true) then
		return done({ edits[args[1]] })
	elseif string.find(sql, "FROM images WHERE key", 1, true) then
		local v = images[args[1]]
		return done(if v then { { key = args[1], mime = v.mime, w = v.w, h = v.h } } else {})
	elseif string.find(sql, "FROM image_links", 1, true) then
		for _, v in links do
			if v == args[1] then
				return done({ { x = 1 } })
			end
		end
		return done({})
	end
	error("unexpected SQL " .. sql)
end
local z = {
	sleep = function()
		return done(nil)
	end,
	task = function(f)
		table.insert(tasks, f)
	end,
	json = { encode = function(t)
		return t
	end, decode = function(t)
		return t
	end },
	db = db,
	test_clock = function()
		return clock
	end,
}
local function drain()
	local guard = 0
	while #tasks > 0 do
		guard += 1
		assert(guard < 100, "tasks never settle")
		local f = table.remove(tasks, 1)
		f()
	end
end

local designs, kv = {}, {}
local commits = {}
local Designs = {}
function Designs.get(did)
	return designs[did]
end
function Designs.exists(did)
	return designs[did] ~= nil
end
function Designs.commit(d, label, by, chat)
	d.version += 1
	d.saved = copy(d.doc)
	table.insert(commits, { label = label, by = by, chat = chat })
	return { version = d.version, seq = #commits }
end
function Designs.rollback(d)
	d.doc = copy(d.saved)
end
function Designs.kv_get(k)
	return copy(kv[k])
end
function Designs.kv_set(k, v)
	kv[k] = copy(v)
end
local locked = false
local function exclusive(did, fn, ...)
	assert(not locked, "exclusive is not reentrant")
	locked = true
	local r = table.pack(pcall(fn, ...))
	locked = false
	if not r[1] then
		error(r[2], 0)
	end
	return table.unpack(r, 2, r.n)
end
local events, told = {}, {}
local controller = { st = { localImage = false }, queued = {}, cancelled = {} }
function controller.state()
	return table.clone(controller.st)
end
function controller.enqueue(args, onDone, onEnd)
	table.insert(controller.queued, { args = args, onDone = onDone, onEnd = onEnd })
	return { ticket = "g" .. #controller.queued, status = "queued" }
end
function controller.cancel(t)
	table.insert(controller.cancelled, t)
end

local E = Mod.install({
	zeron = z,
	emit = function(name, ev)
		table.insert(events, { name = name, ev = ev })
	end,
	exclusive = exclusive,
	tell_changed = function(d, c, by, label)
		table.insert(told, label)
	end,
	controller = function()
		return controller
	end,
}, { Designs = Designs, Edit = Edit, Images = Images, Svg = Svg, Resolve = Resolve, svgTarget = svgTarget })

local photo = Images.put(scene(96, 72))
local logo = Images.put(logo64())
local function fresh()
	designs.d1 = {
		did = "d1", version = 3, rootv = {},
		doc = { version = "1.0", children = {
			{ id = "page", type = "frame", name = "Page", x = 0, y = 0, width = 800, height = 600, children = {
				{ id = "photo", type = "rectangle", name = "Photo", x = 10, y = 20, width = 192, height = 144,
					fill = { type = "image", url = "media:" .. photo.key, mode = "cover" } },
				{ id = "two", type = "rectangle", name = "Two", x = 300, y = 20, width = 96, height = 72,
					fill = { "#ffffff", { type = "image", url = "media:" .. photo.key, mode = "contain" } } },
				{ id = "mark", type = "rectangle", name = "Mark", x = 10, y = 300, width = 80, height = 80,
					fill = { type = "image", url = "media:" .. logo.key, mode = "cover" } },
				{ id = "target", type = "frame", name = "Target", x = 400, y = 300, width = 160, height = 160 },
				{ id = "lockbox", type = "frame", name = "Locked", locked = true, x = 0, y = 500, width = 50, height = 50, children = {
					{ id = "inlock", type = "rectangle", name = "In", width = 10, height = 10, fill = { type = "image", url = "media:" .. photo.key } },
				} },
				{ id = "plain", type = "rectangle", name = "Plain", width = 10, height = 10, fill = "#000000" },
			} },
		} },
	}
	designs.d1.saved = copy(designs.d1.doc)
	commits, told = {}, {}
end
local function node(id)
	return Edit.draft(designs.d1):find(id).node
end
local function key_of(id)
	local f = node(id).fill
	local p = Mod.image_paint(f)
	return (string.gsub(p.url, "^media:", ""))
end
local function decoded(key)
	return C.decode(images[key].bytes)
end
local function alpha(img, x, y)
	return string.byte(img.rows[y + 1], x * 4 + 4)
end

test("remove background applies one undo step and records lineage", function()
	fresh()
	local j = E.enqueue({ did = "d1", layer = "photo", op = "cutout", params = {} })
	eq(j.status, "queued")
	drain()
	local s = E.status(j.ticket)
	eq(s.status, "completed", s.error)
	eq(#commits, 1)
	eq(commits[1].label, "Remove background")
	eq(told[1], "Remove background")
	local k = key_of("photo")
	ok(k ~= photo.key, "fill points at the new picture")
	eq(node("photo").fill.mode, "cover", "paint props kept")
	eq(edits[k].source, photo.key)
	eq(E.original(k), photo.key)
	local img = decoded(k)
	eq(img.w, 96)
	eq(alpha(img, 1, 1), 0, "backdrop cleared")
	eq(alpha(img, 48, 36), 255, "subject kept")
	ok(#events >= 2, "events emitted")
end)

test("a fill list keeps its other paints", function()
	fresh()
	local j = E.enqueue({ did = "d1", layer = "two", op = "cutout" })
	drain()
	eq(E.status(j.ticket).status, "completed")
	local f = node("two").fill
	eq(f[1], "#ffffff")
	eq(f[2].mode, "contain")
	ok(f[2].url ~= "media:" .. photo.key)
end)

test("a changed layer is never overwritten", function()
	fresh()
	local j = E.enqueue({ did = "d1", layer = "photo", op = "cutout" })
	local d = designs.d1
	local draft = Edit.draft(d)
	draft:update("photo", { fill = { type = "image", url = "media:" .. logo.key, mode = "cover" } })
	draft:finish()
	Designs.commit(d, "Person", "person")
	drain()
	local s = E.status(j.ticket)
	eq(s.status, "conflict")
	ok(string.find(s.error, "changed", 1, true), s.error)
	eq(key_of("photo"), logo.key)
end)

test("locked, plain and missing layers are refused", function()
	fresh()
	ok(string.find(E.enqueue({ did = "d1", layer = "inlock", op = "cutout" }).error, "locked", 1, true))
	ok(string.find(E.enqueue({ did = "d1", layer = "plain", op = "cutout" }).error, "no image", 1, true))
	ok(string.find(E.enqueue({ did = "d1", layer = "nope", op = "cutout" }).error, "no longer", 1, true))
	ok(E.enqueue({ did = "d1", layer = "photo", op = "cutout", expectedVersion = 99 }).error)
	ok(E.enqueue({ did = "zz", layer = "photo", op = "cutout" }).error)
end)

test("restore returns to the original and says when there is nothing", function()
	fresh()
	E.enqueue({ did = "d1", layer = "photo", op = "cutout" })
	drain()
	E.enqueue({ did = "d1", layer = "photo", op = "cutout", params = { tolerance = 40 } })
	drain()
	local r = E.restore("d1", { "photo" })
	eq(r.restored[1], "photo")
	eq(key_of("photo"), photo.key, "back to the first original through two edits")
	eq(commits[#commits].label, "Restore original image")
	local again = E.restore("d1", { "photo" })
	ok(again.error and string.find(again.error, "original", 1, true))
end)

test("replace with a colour gives an opaque picture", function()
	fresh()
	local j = E.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "color", color = "#102030" } })
	drain()
	eq(E.status(j.ticket).status, "completed")
	local img = decoded(key_of("photo"))
	local r, g, b, a = string.byte(img.rows[2], 5, 8)
	eq(r, 16)
	eq(g, 32)
	eq(a, 255)
	r, g, b, a = string.byte(img.rows[37], 48 * 4 + 1, 48 * 4 + 4)
	eq(r, 200)
	eq(b, 40)
end)

test("replace from a prompt uses only the local model, else waits for the agent", function()
	fresh()
	ok(E.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local" } }).error, "prompt required")
	controller.st.localImage = false
	local j = E.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local", prompt = "slate" } })
	eq(j.status, "needs_agent")
	eq(#controller.queued, 0, "nothing sent anywhere")
	-- the agent supplies the background
	local bg = Images.put(scene(40, 20, false))
	local r = E.background(j.ticket, images[bg.key].b64)
	eq(r.status, "queued")
	drain()
	eq(E.status(j.ticket).status, "completed")
	-- with a local model the job queues on the image slot
	fresh()
	controller.st.localImage = true
	local j2 = E.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local", prompt = "slate" } })
	eq(j2.status, "generating")
	local q = controller.queued[#controller.queued]
	eq(q.args.prompt, "slate")
	ok(q.args.width >= 256 and q.args.height >= 256)
	q.onDone(images[bg.key].b64)
	drain()
	eq(E.status(j2.ticket).status, "completed")
	-- cancel while generating
	fresh()
	local j3 = E.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local", prompt = "x" } })
	eq(E.cancel(j3.ticket).status, "cancelled")
	eq(controller.cancelled[#controller.cancelled], j3.generation)
	local late = controller.queued[#controller.queued].onDone(images[bg.key].b64)
	eq(late.status, "failed")
	drain()
	eq(#commits, 0)
	controller.st.localImage = false
	ok(E.background(j3.ticket, "AAAA").error)
end)

test("vectorize in place hides the raster and restore brings it back", function()
	fresh()
	local j = E.enqueue({ did = "d1", layer = "mark", op = "vectorize", params = { colors = 3 } })
	drain()
	local s = E.status(j.ticket)
	eq(s.status, "completed", s.error)
	eq(node("mark").enabled, false)
	local made = Edit.draft(designs.d1):find(s.target)
	ok(made, "vector frame exists")
	eq(made.parent.id, "page")
	eq(made.node.name, "Mark vector")
	eq(made.node.x, 10)
	ok(#(made.node.children or {}) >= 1, "has paths")
	local info = E.info("d1", { s.target, "mark" })
	ok(info.layers[1].vector)
	local r = E.restore("d1", { s.target })
	eq(r.restored[1], s.target)
	ok(node("mark").enabled ~= false)
	ok(Edit.draft(designs.d1):find(s.target) == nil, "vector removed")
end)

test("vectorize beside and into a frame", function()
	fresh()
	local j = E.enqueue({ did = "d1", layer = "mark", op = "vectorize", params = { placement = "beside" } })
	drain()
	local s = E.status(j.ticket)
	eq(s.status, "completed", s.error)
	ok(node("mark").enabled ~= false)
	eq(Edit.draft(designs.d1):find(s.target).node.x, 10 + 80 + 40)
	local r = Mod.parse_generate("target", "mark", "vectorize-image")
	local j2 = E.enqueue({ did = "d1", layer = r.layer, op = r.op, params = r.params })
	drain()
	local s2 = E.status(j2.ticket)
	eq(s2.status, "completed", s2.error)
	eq(Edit.draft(designs.d1):find(s2.target).parent.id, "target")
end)

test("a batch runs every layer in turn", function()
	fresh()
	local a = E.enqueue({ did = "d1", layer = "photo", op = "cutout" })
	local b = E.enqueue({ did = "d1", layer = "two", op = "cutout" })
	drain()
	eq(E.status(a.ticket).status, "completed")
	eq(E.status(b.ticket).status, "completed")
	eq(#commits, 2)
	eq(#E.list("d1") >= 2, true)
end)

test("Generate arguments in both orders", function()
	local r = Mod.parse_generate("photo", "", "remove-background")
	eq(r.op, "cutout")
	eq(r.layer, "photo")
	r = Mod.parse_generate("remove-background", "photo")
	eq(r.layer, "photo")
	r = Mod.parse_generate("replace-background", "photo", "on slate")
	eq(r.params.prompt, "on slate")
	eq(r.params.provider, "local")
	r = Mod.parse_generate("vectorize-image", "frame1", "img1")
	eq(r.layer, "img1")
	eq(r.params.target, "frame1")
	eq(Mod.parse_generate("photo", "a cat", "image"), nil)
	ok(not pcall(Mod.parse_generate, "photo", "", "replace-background"))
	fresh()
	local res = E.submit(designs.d1, { imageEdits = { Mod.parse_generate("photo", "", "remove-background") } }, "chat1")
	eq(res[1].status, "queued")
	drain()
	eq(commits[1].by, "agent")
	eq(commits[1].chat, "chat1")
end)

test("preview is small and throwaway", function()
	fresh()
	local before = 0
	for _ in images do
		before += 1
	end
	local p = E.preview({ did = "d1", layer = "photo", op = "cutout", params = { strokes = { { mode = "erase", r = 30, pts = { 0.5, 0.5 } } } } })
	ok(p.key, p.error)
	ok(p.w <= 720)
	local img = decoded(p.key)
	eq(alpha(img, 48, 36), 0, "erase stroke shows in the preview")
	E.drop_preview("d1", "photo")
	eq(images[p.key], nil, "unlinked preview dropped")
	local v = E.preview({ did = "d1", layer = "mark", op = "vectorize" })
	ok(v.layers and #v.layers >= 1, v.error)
	ok(string.find(v.layers[1].d, "^M ") ~= nil)
	eq(#commits, 0, "preview never changes the design")
end)

test("unsupported sources say what to do", function()
	fresh()
	nkey += 1
	images["gif1"] = { bytes = "GIF89a....", b64 = C.encode64("GIF89a...."), mime = "image/gif", w = 4, h = 4 }
	local d = designs.d1
	local draft = Edit.draft(d)
	draft:update("photo", { fill = { type = "image", url = "media:gif1" } })
	draft:finish()
	Designs.commit(d, "gif", "person")
	local info = E.info("d1", { "photo" })
	eq(info.layers[1].editable, false)
	local j = E.enqueue({ did = "d1", layer = "photo", op = "cutout" })
	drain()
	local s = E.status(j.ticket)
	eq(s.status, "failed")
	ok(string.find(s.error, "GIF", 1, true), s.error)
end)

test("generation: explicit model, failed and cancelled ends, once only, late replies, timeout, retry", function()
	fresh()
	controller.st.localImage = true
	local bg = Images.put(scene(40, 20, false))
	local j = E.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local", prompt = "dunes", model = "fixture-detailed" } })
	local q = controller.queued[#controller.queued]
	eq(q.args.provider, "fixture-detailed", "the chosen model is passed")
	ok(type(q.onEnd) == "function", "an end callback is given")
	q.onEnd({ ticket = j.generation, status = "failed", error = "provider crashed" })
	local s = E.status(j.ticket)
	eq(s.status, "failed")
	eq(s.error, "provider crashed")
	q.onEnd({ ticket = j.generation, status = "cancelled" })
	eq(E.status(j.ticket).status, "failed", "a second end changes nothing")
	eq(q.onDone(images[bg.key].b64).status, "failed", "a late picture is refused")
	drain()
	eq(#commits, 0)
	-- the worker cancelled it: cancelled, not failed
	local j2 = E.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local", prompt = "dunes" } })
	local q2 = controller.queued[#controller.queued]
	eq(q2.args.provider, nil, "without a model the first configured one")
	q2.onEnd({ ticket = j2.generation, status = "cancelled", error = "Cancelled" })
	eq(E.status(j2.ticket).status, "cancelled")
	-- retry: a new ticket on the current image, the old one stays as it ended
	local r = E.retry(j.ticket)
	ok(r.ticket and r.ticket ~= j.ticket, r.error)
	eq(r.retry_of, j.ticket)
	eq(r.status, "generating")
	eq(controller.queued[#controller.queued].args.provider, "fixture-detailed", "the retry keeps the model")
	controller.queued[#controller.queued].onDone(images[bg.key].b64)
	drain()
	eq(E.status(r.ticket).status, "completed")
	ok(E.retry(r.ticket).error, "a completed edit is not retried")
	-- no answer at all: it times out once and the generation is cancelled
	fresh()
	local j3 = E.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local", prompt = "late" } })
	local q3 = controller.queued[#controller.queued]
	clock += 601
	local s3 = E.status(j3.ticket)
	eq(s3.status, "failed")
	ok(string.find(s3.error, "too long", 1, true), s3.error)
	eq(controller.cancelled[#controller.cancelled], j3.generation)
	eq(q3.onDone(images[bg.key].b64).status, "failed", "the picture after the timeout is dropped")
	q3.onEnd({ status = "cancelled" })
	eq(E.status(j3.ticket).status, "failed")
	drain()
	eq(#commits, 0)
	-- a failing enqueue says why
	local real = controller.enqueue
	controller.enqueue = function()
		return { error = "Too many generations are waiting" }
	end
	local j4 = E.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local", prompt = "x" } })
	eq(E.status(j4.ticket).status, "failed")
	eq(E.status(j4.ticket).error, "Too many generations are waiting")
	controller.enqueue = real
	controller.st.localImage = false
end)

-- ── the native path: a stand-in zeron.image built on the same Luau pass ──
local O = require("./engine/imgops")
local nat = { pics = {}, n = 0, calls = {}, cancelled = {}, on_apply = nil }
local function failed_promise(msg)
	return { await = function()
		error(msg, 0)
	end }
end
local z2 = table.clone(z)
z2.image = function(args)
	table.insert(nat.calls, args.action)
	local a = args.action
	if a == "ping" then
		return done({ version = 1 })
	elseif a == "decode" then
		local okd, img = pcall(function()
			return C.decode(C.decode64(args.base64))
		end)
		if not okd then
			return failed_promise(C.message(img))
		end
		nat.n += 1
		local tok = "t" .. nat.n
		nat.pics[tok] = img
		return done({ token = tok, w = img.w, h = img.h, scale = 1, source_w = img.w, source_h = img.h, format = "png" })
	elseif a == "grid" then
		local img = nat.pics[args.token]
		if not img then
			return failed_promise("That picture is no longer open: decode it again")
		end
		return done(O.grid(img, args.side))
	elseif a == "resize" then
		local img = nat.pics[args.token]
		local k = math.min(1, args.max_side / math.max(img.w, img.h))
		nat.n += 1
		local tok = "t" .. nat.n
		nat.pics[tok] = O.cover(img, math.max(1, math.floor(img.w * k + 0.5)), math.max(1, math.floor(img.h * k + 0.5)))
		return done({ token = tok, w = nat.pics[tok].w, h = nat.pics[tok].h })
	elseif a == "apply" then
		if nat.on_apply then
			nat.on_apply()
		end
		if nat.cancelled[args.token] then
			return failed_promise("cancelled")
		end
		local img = nat.pics[args.token]
		local over = nil
		if args.over and args.over.token then
			over = O.cover(nat.pics[args.over.token], img.w, img.h)
		elseif args.over then
			over = O.solid(img.w, img.h, args.over.color)
		end
		local mask = table.clone(args.mask)
		local rows = O.pass(img, mask, over)
		local png = C.encode_png({ w = img.w, h = img.h, rows = rows })
		return done({ base64 = C.encode64(png), w = img.w, h = img.h, bytes = #png })
	elseif a == "cancel" then
		nat.cancelled[args.token] = true
		return done({ cancelled = true })
	elseif a == "release" then
		nat.pics[args.token] = nil
		nat.cancelled[args.token] = nil
		return done({ released = true })
	end
	return failed_promise("zeron.image can't " .. tostring(a))
end
local N = Mod.install({
	zeron = z2,
	emit = function() end,
	exclusive = exclusive,
	tell_changed = function() end,
	controller = function()
		return controller
	end,
}, { Designs = Designs, Edit = Edit, Images = Images, Svg = Svg, Resolve = Resolve, svgTarget = svgTarget })

test("native: decode, grid and apply off the VM, same result as Luau", function()
	fresh()
	ok(N.has_native(), "zeron.image answers ping")
	nat.calls = {}
	local j = N.enqueue({ did = "d1", layer = "photo", op = "cutout" })
	drain()
	local s = N.status(j.ticket)
	eq(s.status, "completed", s.error)
	eq(s.scale, 1)
	eq(s.source_w, 96)
	local seen = table.concat(nat.calls, ",")
	ok(string.find(seen, "decode,grid,apply", 1, true), seen)
	local native_key = key_of("photo")
	-- the Luau path on the same picture gives the same pixels
	fresh()
	E.enqueue({ did = "d1", layer = "photo", op = "cutout" })
	drain()
	eq(images[key_of("photo")].bytes, images[native_key].bytes, "identical picture")
end)

test("native: replace over a picture, vectorize, preview with apply size", function()
	fresh()
	local bg = Images.put(scene(40, 20, false))
	local j = N.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "image", backgroundKey = bg.key } })
	drain()
	eq(N.status(j.ticket).status, "completed", N.status(j.ticket).error)
	local img = decoded(key_of("photo"))
	local _, _, _, a = string.byte(img.rows[2], 5, 8)
	eq(a, 255, "opaque over the backdrop")
	local v = N.enqueue({ did = "d1", layer = "mark", op = "vectorize", params = { placement = "beside" } })
	drain()
	eq(N.status(v.ticket).status, "completed", N.status(v.ticket).error)
	local p = N.preview({ did = "d1", layer = "photo", op = "cutout" })
	ok(p.key, p.error)
	eq(p.native, true)
	eq(p.apply_w, 96)
	eq(p.source_w, 96)
	eq(p.scale, 1)
	local info = N.info("d1", { "photo" })
	eq(info.native, true)
	eq(info.layers[1].apply_w, 96)
end)

test("native: cancel during the full-size pass ends the job once, picture decoded afresh", function()
	fresh()
	local j
	nat.on_apply = function()
		nat.on_apply = nil
		local c = N.cancel(j.ticket)
		eq(c.status, "processing", "the job ends when the pass returns")
	end
	nat.calls = {}
	j = N.enqueue({ did = "d1", layer = "photo", op = "cutout" })
	drain()
	local s = N.status(j.ticket)
	eq(s.status, "cancelled")
	eq(#commits, 0)
	ok(string.find(table.concat(nat.calls, ","), "cancel", 1, true), "the engine was told")
	nat.calls = {}
	local j2 = N.enqueue({ did = "d1", layer = "photo", op = "cutout" })
	drain()
	eq(N.status(j2.ticket).status, "completed", N.status(j2.ticket).error)
	eq(nat.calls[1], "decode", "the cancelled picture is not reused")
end)

test("native: WebP and GIF are editable, a damaged picture fails clearly", function()
	fresh()
	images["webp1"] = { bytes = "RIFF....WEBPVP8 ", b64 = C.encode64("RIFF....WEBPVP8 "), mime = "image/webp", w = 4, h = 4 }
	local d = designs.d1
	local draft = Edit.draft(d)
	draft:update("photo", { fill = { type = "image", url = "media:webp1" } })
	draft:finish()
	Designs.commit(d, "webp", "person")
	eq(N.info("d1", { "photo" }).layers[1].editable, true)
	eq(E.info("d1", { "photo" }).layers[1].editable, false, "the Luau path still refuses WebP")
	local j = N.enqueue({ did = "d1", layer = "photo", op = "cutout" })
	drain()
	local s = N.status(j.ticket)
	eq(s.status, "failed")
	ok(type(s.error) == "string" and #s.error > 0)
end)

test("Luau path labels a reduced picture", function()
	fresh()
	local big = { w = 3000, h = 1500, rows = table.create(1500, string.rep("\60\120\200\255", 3000)) }
	local stored = Images.put(C.encode64(C.encode_png(big)))
	local d = designs.d1
	local draft = Edit.draft(d)
	draft:update("photo", { fill = { type = "image", url = "media:" .. stored.key } })
	draft:finish()
	Designs.commit(d, "big", "person")
	local info = E.info("d1", { "photo" })
	eq(info.layers[1].apply_w, 1500, "4.5 MP is halved for Luau")
	local p = E.preview({ did = "d1", layer = "photo", op = "cutout" })
	ok(p.key, p.error)
	eq(p.apply_w, 1500)
	eq(p.source_w, 3000)
	ok(p.scale < 1)
	eq(N.info("d1", { "photo" }).layers[1].apply_w, 3000, "native keeps full size")
end)

-- ── with lane 17's own controller (render.luau), when the assembly has it ──
if MODE == "gen17" then
	local W = { t = 1000, tasks = {}, handlers = {} }
	local wz = {
		json = { encode = function()
			return "json"
		end },
		sleep = function(d)
			return { await = function()
				coroutine.yield(d)
			end }
		end,
		test_clock = function()
			return math.floor(W.t)
		end,
	}
	function wz.tool(t)
		W.handlers[t.name] = t.run
	end
	local function step(task)
		local okr, a = coroutine.resume(task.co, task.args)
		task.args = nil
		if not okr then
			error(a, 0)
		end
		if coroutine.status(task.co) == "dead" then
			task.done, task.result = true, a
			local i = table.find(W.tasks, task)
			if i then
				table.remove(W.tasks, i)
			end
		else
			task.wake = W.t + a
		end
	end
	local function spawn(fn, args)
		local task = { co = coroutine.create(fn), wake = W.t, args = args }
		table.insert(W.tasks, task)
		step(task)
		return task
	end
	function wz.task(fn)
		spawn(fn)
	end
	local function run(sec)
		local stop = W.t + sec
		while true do
			local best = nil
			for _, task in W.tasks do
				if task.wake <= stop and (best == nil or task.wake < best.wake) then
					best = task
				end
			end
			if not best then
				break
			end
			W.t = math.max(W.t, best.wake)
			step(best)
		end
		W.t = stop
	end
	local _, ctl = require("./engine/render")(wz, function(name, fn)
		W.handlers[name] = fn
	end, function(id)
		return { id = id, kind = "shader" }
	end, function(row, args, bytes)
		return { did = args.did or "new", fill = { type = "image", url = "media:x" } }
	end, function(args)
		return { live = true, did = args.did }
	end)
	local FIX = {
		{ id = "fixture-fast", label = "Fixture Flare", kind = "image", hint = "fast" },
		{ id = "fixture-detailed", label = "Fixture Sunburst", kind = "image", hint = "detailed" },
	}
	local function poll()
		local p = spawn(W.handlers["render_next"], { images = true, live = true, providers = FIX })
		run(0.05)
		return p.result
	end
	local function reply(args)
		return spawn(W.handlers["render_result"], args).result
	end
	local G = Mod.install({
		zeron = z, emit = function() end, exclusive = exclusive, tell_changed = function() end,
		controller = function()
			return ctl
		end,
	}, { Designs = Designs, Edit = Edit, Images = Images, Svg = Svg, Resolve = Resolve, svgTarget = svgTarget })
	local bg = Images.put(scene(40, 20, false))

	test("lane 17 controller: models listed, combined jobs, the chosen model, delivery", function()
		fresh()
		poll()
		local info = G.info("d1", { "photo" })
		eq(info.localImage, true)
		eq(#info.providers, 2)
		eq(info.providers[2].id, "fixture-detailed")
		local r = G.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local", prompt = "dunes", model = "fixture-detailed" } })
		local c = G.enqueue({ did = "d1", layer = "two", op = "cutout" })
		local v = G.enqueue({ did = "d1", layer = "mark", op = "vectorize", params = { placement = "beside" } })
		eq(r.status, "generating")
		drain()
		eq(G.status(c.ticket).status, "completed", "a cutout runs while the backdrop is generated")
		eq(G.status(v.ticket).status, "completed")
		local job = poll()
		eq(job.ticket, r.generation)
		eq(job.provider, "fixture-detailed")
		eq(job.prompt, "dunes")
		reply({ ticket = job.ticket, base64 = images[bg.key].b64 })
		run(0.2)
		drain()
		local s = G.status(r.ticket)
		eq(s.status, "completed", s.error)
		eq(ctl.status(r.generation).status, "completed")
		eq(commits[#commits].label, "Replace background")
	end)

	test("lane 17 controller: a failed model ends the edit as failed, retry succeeds", function()
		fresh()
		local r = G.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local", prompt = "x" } })
		local job = poll()
		eq(job.ticket, r.generation)
		eq(job.provider, nil, "no model chosen: the worker's first")
		reply({ ticket = job.ticket, error = "Model crashed" })
		run(0.2)
		drain()
		local s = G.status(r.ticket)
		eq(s.status, "failed")
		ok(string.find(tostring(s.error), "crashed", 1, true), s.error)
		local again = G.retry(r.ticket)
		eq(again.status, "generating", again.error)
		local job2 = poll()
		eq(job2.ticket, again.generation)
		reply({ ticket = job2.ticket, base64 = images[bg.key].b64 })
		run(0.2)
		drain()
		eq(G.status(again.ticket).status, "completed", G.status(again.ticket).error)
		eq(G.status(r.ticket).status, "failed", "the first ticket stays as it ended")
	end)

	test("lane 17 controller: cancelling while generating is cancelled on both sides, the late answer dropped", function()
		fresh()
		local r = G.enqueue({ did = "d1", layer = "photo", op = "replace", params = { provider = "local", prompt = "x" } })
		local job = poll()
		eq(G.cancel(r.ticket).status, "cancelled")
		eq(ctl.status(r.generation).status, "cancelled")
		local p = poll()
		eq(p.cancel and p.cancel[1], job.ticket, "the worker is told to stop")
		reply({ ticket = job.ticket, base64 = images[bg.key].b64 })
		run(0.2)
		drain()
		eq(G.status(r.ticket).status, "cancelled")
		eq(#commits, 0)
	end)
else
	print("(lane 17's controller with onEnd is not in this assembly: its tests skipped)")
end

print(`imgedit engine: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures")
end
