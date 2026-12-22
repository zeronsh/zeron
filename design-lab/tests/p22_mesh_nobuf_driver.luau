--!nonstrict
-- Lane 22: SVG and PDF mesh export on a service without `buffer`. Run by
-- tests/p22_export_test.py from a scratch copy in which every module (this
-- driver too) starts with `local buffer = nil`, so any use of the library
-- fails as it would on the service. Exports go through engine/vx_delivery
-- (the service path), inside tasks that lane 11's MeshHtml yields from.
local Delivery = require("./engine/vx_delivery")
local List = require("./engine/vx_list")
local Pdf = require("./engine/vx_pdf")
local Font = require("./engine/vx_font")
local MeshScene = require("./engine/mesh_scene")
local MeshPaint = require("./tab/mesh_paint")
local MeshHtml = require("./engine/mesh_html")
local Docs = require("./mesh_docs")

local function emit(tag: string, body: string)
	print(`<<<{tag}`)
	print(body)
	print(`>>>{tag}`)
end
local lines = {}
local function nl(k: string, v: any)
	table.insert(lines, `{k}={tostring(v)}`)
end

-- the emulation holds: no `buffer` here or in the modules
nl("buffer_type", type(buffer))
nl("list_has_buffer", List.has_buffer())
local mp = MeshScene.paint(Docs.translucent())
local okp, perr = pcall(MeshPaint.png_base64, mp.mesh, mp.colors, 8, 8)
nl("meshpaint_png_fails", not okp)
nl("meshpaint_png_error", (string.gsub(tostring(perr), "\n", " ")))
nl("mesh_html", List.MeshHtml ~= nil)

-- a service task: MeshHtml yields through zeron.sleep(0):await()
local MAIN = coroutine.running() -- (the plain CLI's thread: never yielded from)
local yields = 0
MeshHtml.use({ sleep = function(_s: number)
	return { await = function()
		if coroutine.running() ~= MAIN then
			yields += 1
			coroutine.yield("sleep")
		end
	end }
end })
local function task(fn: () -> any): (any, number)
	local co = coroutine.create(fn)
	local res, resumes = nil, 0
	while coroutine.status(co) ~= "dead" do
		local ok, v = coroutine.resume(co)
		if not ok then
			error(v, 0)
		end
		resumes += 1
		res = v
	end
	return res, resumes - 1
end

local other = Docs.curved()
other.colors[5] = "#123456"
local docs = { mx = Docs.mx(), many = Docs.many(20), ia = Docs.one(Docs.curved()), ib = Docs.one(other) }
Delivery.bind({ zeron = {}, held = function(did)
	return if docs[did] then { did = did, doc = docs[did] } else nil
end })
local function export(args: any): (any, number)
	return task(function()
		return Delivery.export(args)
	end)
end
local function warns(r: any): string
	return table.concat(r.warnings or {}, "\n")
end

-- 1. the three meshes as SVG and PDF
yields = 0
local r_svg, n1 = export({ did = "mx", format = "svg" })
nl("svg_error", r_svg.error)
nl("svg_partial", r_svg.partial)
nl("svg_task_yields", yields)
emit("nb_svg", r_svg.files and r_svg.files[1].text or "")
emit("nb_svg_warn", warns(r_svg))
local r_pdf = export({ did = "mx", format = "pdf" })
nl("pdf_error", r_pdf.error)
emit("nb_pdf", r_pdf.files and r_pdf.files[1].base64 or "")
emit("nb_pdf_warn", warns(r_pdf))
-- the mask bytes for the translucent mesh, as the buffer run makes them
local alpha = List.mesh_alpha({ mesh = mp.mesh, colors = mp.colors, w = 100, h = 60 })
nl("alpha_size", `{alpha.w}x{alpha.h}`)
emit("nb_alpha", Font.base64(alpha.bytes))
_ = n1

-- 2. many layers in one export (two frames) share its pixels
local saved_px = List.MESH_PIXELS
List.MESH_PIXELS = 200000
local frames = Delivery.frames({ did = "many" })
local files, fw = task(function()
	return { Delivery.svg_files(frames, { slots = true }) }
end)
_ = fw
emit("many_svg_1", files[1][1].svg)
emit("many_svg_2", files[1][2].svg)
nl("many_dropped", #(files[1][1].dropped or {}) + #(files[1][2].dropped or {}))
emit("many_warn", table.concat(files[2], "\n"))
local r_many = export({ did = "many", format = "svg" })
nl("many_refused", r_many.error ~= nil and string.find(r_many.error, "pass partial = true", 1, true) ~= nil)
local r_many_p = export({ did = "many", format = "svg", partial = true })
nl("many_partial", r_many_p.partial)
-- the PDF masks count against the same kind of budget: none needed here
List.MESH_PIXELS = saved_px

-- 3. the export's time: none left, every mesh left out, never drawn late
local saved_s = List.MESH_SECONDS
List.MESH_SECONDS = 0
local r_t = export({ did = "mx", format = "svg" })
nl("time_refused", r_t.error ~= nil)
emit("time_error", tostring(r_t.error))
local r_tp = export({ did = "mx", format = "svg", partial = true })
nl("time_partial", r_tp.partial)
nl("time_images", select(2, string.gsub(r_tp.files[1].text, "data%-vx%-mesh", "")))
emit("time_warn", warns(r_tp))
local r_tpdf = export({ did = "mx", format = "pdf" })
nl("time_pdf_error", r_tpdf.error)
emit("time_pdf_warn", warns(r_tpdf))
List.MESH_SECONDS = saved_s

-- 4. a raster that fails: refused, or left out with partial
local real = List.MeshHtml
List.MeshHtml = { image = function()
	error("boom", 0)
end, size = real.size, base64 = real.base64 }
local r_e = export({ did = "mx", format = "svg" })
nl("err_refused", r_e.error ~= nil)
local r_ep = export({ did = "mx", format = "svg", partial = true })
nl("err_partial", r_ep.partial)
emit("err_warn", warns(r_ep))
-- MeshHtml says it couldn't (its stand-in reason), never a linear substitute
List.MeshHtml = { image = function()
	return nil, 0, 0, "past the export's mesh time"
end, size = real.size, base64 = real.base64 }
local r_s = export({ did = "mx", format = "svg", partial = true })
nl("stand_partial", r_s.partial)
nl("stand_linear", string.find(r_s.files[1].text, "linear-gradient", 1, true) ~= nil)
emit("stand_warn", warns(r_s))
-- without lane 11's module at all: the window's piece (negative control)
List.MeshHtml = nil
local r_n = export({ did = "mx", format = "svg" })
nl("none_refused", r_n.error ~= nil)
emit("none_error", tostring(r_n.error))
List.MeshHtml = real

-- 5. two documents' exports interleaved: each as it is alone, budgets apart
local saved_slice = MeshHtml.SLICE
MeshHtml.SLICE = 0 -- (yield at every checkpoint)
List.MESH_PIXELS = 80000 -- one mesh fits; two together would not
local solo_a = export({ did = "ia", format = "svg" })
local solo_b = export({ did = "ib", format = "svg" })
MeshHtml.forget()
local ra, rb
local ca = coroutine.create(function()
	ra = Delivery.export({ did = "ia", format = "svg" })
end)
local cb = coroutine.create(function()
	rb = Delivery.export({ did = "ib", format = "svg" })
end)
local both_suspended, turns = false, 0
while coroutine.status(ca) ~= "dead" or coroutine.status(cb) ~= "dead" do
	for _, co in { ca, cb } do
		if coroutine.status(co) ~= "dead" then
			local ok, e = coroutine.resume(co)
			if not ok then
				error(e, 0)
			end
			turns += 1
		end
	end
	if coroutine.status(ca) == "suspended" and coroutine.status(cb) == "suspended" then
		both_suspended = true
	end
end
nl("il_both_suspended", both_suspended)
nl("il_turns", turns)
nl("il_a_same", ra.files[1].text == solo_a.files[1].text)
nl("il_b_same", rb.files[1].text == solo_b.files[1].text)
nl("il_a_error", ra.error)
nl("il_b_error", rb.error)
nl("il_warn", warns(ra) .. "|" .. warns(rb))
-- a's again after b's, with lane 11's cache holding b's layer
local again_a = export({ did = "ia", format = "svg" })
nl("again_a_same", again_a.files[1].text == solo_a.files[1].text)
nl("a_differs_b", solo_a.files[1].text ~= solo_b.files[1].text)
emit("il_a_svg", solo_a.files[1].text)
List.MESH_PIXELS = saved_px
MeshHtml.SLICE = saved_slice

emit("nbx", table.concat(lines, "\n"))

-- ── deadlines inside a layer (MeshHtml.image's optional limits, the export's
-- time left): deterministic expiry at a chosen checkpoint through lane 11's
-- probe, cold and warm, synchronous and yielding; the PDF mask's rows under a
-- stepped clock; nothing kept from a stopped layer; the next export works ──
local dl = {}
local function dn(k: string, v: any)
	table.insert(dl, `{k}={tostring(v)}`)
end
local seen = 0
local function expire_at(k: number)
	seen = 0
	MeshHtml.probe = function(ctx: any)
		seen += 1
		if seen == k and ctx.deadline then
			ctx.deadline = -1 -- (as if the caller's time ran out here)
		end
	end
end
local cp = MeshScene.paint(Docs.curved())
local box = { w = 160, h = 100 }
local function image(lim: any?): (string?, number, number, string?)
	return MeshHtml.image({ mesh = cp.mesh, colors = cp.colors }, box, 2, lim)
end
MeshHtml.forget()
MeshHtml.probe = nil
local ref_png, rw0, rh0 = image({ seconds = 60 })
dn("ref_size", `{rw0}x{rh0}`)
-- no limits: as before (the probe finds no deadline to move)
MeshHtml.forget()
expire_at(1)
local plain = image()
dn("nolimit_same", plain == ref_png)
-- cold, synchronous: stops at checkpoint 3, keeps nothing
MeshHtml.forget()
local kb = MeshHtml.kept_bytes()
expire_at(3)
local png, _, _, why = image({ seconds = 60 })
dn("cold_sync", `{png == nil} {why} at={seen} kept={MeshHtml.kept_bytes() == kb}`)
MeshHtml.probe = nil
dn("cold_sync_next_same", image({ seconds = 60 }) == ref_png)
-- cold, yielding (a service task, a yield at every checkpoint)
local saved_slice2 = MeshHtml.SLICE
MeshHtml.SLICE = 0
MeshHtml.forget()
yields = 0
expire_at(6)
local ty = task(function()
	return { image({ seconds = 60 }) }
end)
dn("cold_yield", `{ty[1] == nil} {ty[4]} at={seen} yields={yields} kept={MeshHtml.kept_bytes() == 0}`)
MeshHtml.probe = nil
local ty2 = task(function()
	return { image({ seconds = 60 }) }
end)
dn("cold_yield_next_same", ty2[1] == ref_png)
MeshHtml.SLICE = saved_slice2
-- warm: the cached layer comes back without drawing (no checkpoint reached)
expire_at(1)
local wp = image({ seconds = 60 })
dn("warm", `{wp == ref_png} checkpoints={seen}`)
-- warm but no time left: nothing at all
dn("warm_none", `{(image({ seconds = 0 })) == nil} {select(4, image({ seconds = 0 }))}`)
-- warm, another size (not cached): stopped mid-layer
expire_at(2)
local op = MeshHtml.image({ mesh = cp.mesh, colors = cp.colors }, { w = 150, h = 100 }, 2, { seconds = 60 })
dn("warm_other_stopped", `{op == nil} at={seen}`)
MeshHtml.probe = nil
-- the pixels cap: never more than asked
local cpng, cw, ch = image({ seconds = 60, pixels = 5000 })
dn("capped", `{cpng ~= nil} {cw * ch <= 5000} {cw}x{ch}`)
dn("cap_floor", select(4, image({ seconds = 60, pixels = 10 })))

-- through the export: the time runs out inside the first layer; the rest are
-- left out without being drawn, each attempt charged
local real_clock = List.clock
local offset = 0
List.clock = function()
	return os.clock() + offset
end
local calls = 0
local real_image = MeshHtml.image
MeshHtml.image = function(...)
	calls += 1
	return real_image(...)
end
MeshHtml.forget()
seen = 0
MeshHtml.probe = function(ctx: any)
	seen += 1
	if seen == 2 and ctx.deadline then
		ctx.deadline = -1
		offset = 1e6 -- (and the export's own clock agrees)
	end
end
local r_x = export({ did = "mx", format = "svg" })
dn("export_refused", r_x.error ~= nil)
dn("export_calls", calls)
offset = 0
seen = 0
calls = 0
local r_xp = export({ did = "mx", format = "svg", partial = true })
offset = 0
dn("export_partial", `{r_xp.partial} images={select(2, string.gsub(r_xp.files[1].text, "data%-vx%-mesh", ""))} calls={calls}`)
emit("dl_export_warn", warns(r_xp))
MeshHtml.probe = nil
MeshHtml.image = real_image
-- a failed attempt is charged: its time and its place, no pixels
local fb = List.mesh_budget()
expire_at(2)
local f1, _, _, fwhy = List.mesh_png({ mesh = cp.mesh, colors = cp.colors, w = 160, h = 100 }, fb)
MeshHtml.probe = nil
dn("charged", `{f1 == nil} {fwhy} count={fb.count} failed={fb.failed} spent={fb.spent} used={fb.used > 0}`)
List.clock = real_clock

-- the PDF mask under a stepped clock: stops within its rows
local tick = 0
List.clock = function()
	tick += 1
	return tick * 0.001
end
local mb = List.mesh_budget()
mb.seconds = 0.03
local ma, mwhy = List.mesh_alpha({ mesh = mp.mesh, colors = mp.colors, w = 100, h = 60 }, mb)
dn("mask_stopped", `{ma == nil} {mwhy} reads={tick} failed={mb.failed} spent={mb.spent}`)
tick = 0
local pb = List.mesh_budget()
pb.seconds = 0.03
local pdoc = Delivery.frames({ did = "mx" })
local pg = Pdf.page(pdoc[1], { slots = true, mesh = pb })
dn("mask_pdf_shadings", #pg.shadings + #pg.patterns)
emit("dl_pdf_warn", table.concat(pg.report.order, "\n"))
List.clock = real_clock
-- the next exports, real clock and fresh budgets: as before any of this
local again_svg = export({ did = "mx", format = "svg" })
dn("next_svg_same", again_svg.files ~= nil and again_svg.files[1].text == r_svg.files[1].text)
local again_pdf = export({ did = "mx", format = "pdf" })
emit("dl_next_pdf", again_pdf.files and again_pdf.files[1].base64 or "")
local na = List.mesh_alpha({ mesh = mp.mesh, colors = mp.colors, w = 100, h = 60 })
dn("next_mask_same", na ~= nil and na.bytes == alpha.bytes)

-- real time (not deterministic, measured): a layer whose cost was planned too
-- low runs into its deadline; the gaps between checkpoints; after the last
local kp = MeshScene.paint(Docs.dented())
local function measure(label: string, yielding: boolean)
	local saved_cost = MeshHtml.COST
	MeshHtml.COST = 1e-9 -- (planned as nearly free: drawn big, the deadline stops it)
	MeshHtml.forget()
	local last, gap = os.clock(), 0
	MeshHtml.probe = function(_ctx: any)
		local t = os.clock()
		gap = math.max(gap, t - last)
		last = t
	end
	local big = { w = 1000, h = 1000 }
	local t0 = os.clock()
	local res
	if yielding then
		res = task(function()
			return { MeshHtml.image({ mesh = kp.mesh, colors = kp.colors }, big, 1, { seconds = 0.2 }) }
		end)
	else
		res = { MeshHtml.image({ mesh = kp.mesh, colors = kp.colors }, big, 1, { seconds = 0.2 }) }
	end
	local t1 = os.clock()
	dn(label, string.format("%s %s over=%.3f gap=%.3f tail=%.3f", tostring(res[1] == nil), tostring(res[4]), t1 - t0 - 0.2, gap, t1 - last))
	MeshHtml.probe = nil
	MeshHtml.COST = saved_cost
end
MeshHtml.use(nil) -- (synchronous: no service helpers, no yields)
measure("over_sync", false)
MeshHtml.use({ sleep = function()
	return { await = function()
		if coroutine.running() ~= MAIN then
			coroutine.yield("sleep")
		end
	end }
end })
measure("over_yield", true)
-- a whole 1 Mpx layer (the layer cap): its largest gap and the base64 after it
do
	MeshHtml.forget()
	local last, gap = os.clock(), 0
	MeshHtml.probe = function(_ctx: any)
		local t = os.clock()
		gap = math.max(gap, t - last)
		last = t
	end
	MeshHtml.use(nil)
	local saved_sync = MeshHtml.SYNC_SECONDS
	MeshHtml.SYNC_SECONDS = 120
	local t0 = os.clock()
	local fp, fw2, fh2 = MeshHtml.image({ mesh = kp.mesh, colors = kp.colors }, { w = 1000, h = 1000 }, 1, { seconds = 120 })
	local t1 = os.clock()
	local b64 = MeshHtml.base64(fp or "")
	local t2 = os.clock()
	dn("full_layer", string.format("%dx%d total=%.3f gap=%.3f tail=%.3f base64=%.3f bytes=%d", fw2, fh2, t1 - t0, gap, t1 - last, t2 - t1, #b64))
	MeshHtml.SYNC_SECONDS = saved_sync
	MeshHtml.probe = nil
end
emit("dl", table.concat(dl, "\n"))
