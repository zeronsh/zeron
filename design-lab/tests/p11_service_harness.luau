--!nonstrict
-- Lane 11: the HTML export's mesh layers as the service runs them. Copied
-- by tests/p11_service_test.py into a staging folder next to the plugin's
-- sources (src/<path>.luau, each returning its text); the plugin's modules
-- are loaded with loadstring into environments that have exactly what the
-- service VM gives (crates/engine/src/plugins/service/vm.rs: base minus
-- loadstring and require, table, string, math, utf8, bit32, coroutine, os;
-- no buffer, no debug). Service calls run as tasks (coroutines) and
-- `zeron.sleep(0):await()` yields to a scheduler that times every slice.
-- This file itself runs in the normal CLI: it builds the documents and the
-- reference rasters (tab/mesh_paint with buffer) and prints results for
-- the Python side, which decodes every PNG.
local L = require("../../tests/file_format/lib")
local DesignFile, U = L.DesignFile, L.U
local NMesh = require("../design-lab/tab/mesh_paint") -- normal env: references
local NScene = require("../design-lab/engine/mesh_scene")

local case = (...) or "all"

-- the service's environment ----------------------------------------------------------------
local BASE = {}
for _, k in { "assert", "error", "gcinfo", "getfenv", "getmetatable", "ipairs", "newproxy", "next", "pairs", "pcall", "print", "rawequal", "rawget", "rawlen", "rawset", "select", "setfenv", "setmetatable", "tonumber", "tostring", "type", "typeof", "unpack", "xpcall" } do
	BASE[k] = (getfenv(0) :: any)[k]
end
for _, k in { "table", "string", "math", "utf8", "bit32", "coroutine", "os" } do
	BASE[k] = (getfenv(0) :: any)[k]
end
BASE._G = BASE

local loaded = {}
local function norm(path: string): string
	local parts = {}
	for p in string.gmatch(path, "[^/]+") do
		if p == ".." then
			table.remove(parts)
		elseif p ~= "." then
			table.insert(parts, p)
		end
	end
	return table.concat(parts, "/")
end
local function dir_of(path: string): string
	return string.match(path, "^(.*)/[^/]*$") or ""
end
local sload
local function make_require(from: string)
	return function(rel: string)
		local p = norm((if from == "" then "" else from .. "/") .. rel)
		return sload(p)
	end
end
function sload(p: string): any
	local hit = loaded[p]
	if hit ~= nil then
		return hit.value
	end
	local text = require("./src/" .. p)
	local fn, err = loadstring(text, "=" .. p)
	if not fn then
		error(err)
	end
	local env = setmetatable({ require = make_require(dir_of(p)) }, { __index = BASE })
	setfenv(fn, env)
	local v = fn()
	loaded[p] = { value = v }
	return v
end
local function reset()
	table.clear(loaded)
end

-- tasks and the fake zeron --------------------------------------------------------------------
local tasks = {} -- co -> true
local ready = {} -- runnable coroutines, in order
local slices = {} -- seconds of each resume
local Promise = {}
Promise.__index = Promise
function Promise.await(self)
	local co = coroutine.running()
	if not (co and tasks[co]) then
		error("await works in a task: a handler, a tool, a timer, or zeron.task(fn)", 2)
	end
	table.insert(ready, co)
	coroutine.yield()
end
local fake = {
	sleep = function(_s)
		return setmetatable({}, Promise)
	end,
}
local function task(fn, ...)
	local args = table.pack(...)
	local co
	co = coroutine.create(function()
		return fn(table.unpack(args, 1, args.n))
	end)
	tasks[co] = true
	table.insert(ready, co)
	return co
end
local results = {}
local function run_all()
	while #ready > 0 do
		local co = table.remove(ready, 1)
		local t = os.clock()
		local ok, v = coroutine.resume(co)
		table.insert(slices, os.clock() - t)
		if coroutine.status(co) == "dead" then
			tasks[co] = nil
			results[co] = { ok = ok, value = v }
		end
	end
end
local function slice_stats(from: number): (number, number)
	local most, n = 0, 0
	for i = from, #slices do
		most = math.max(most, slices[i])
		n += 1
	end
	return most, n
end

-- documents ------------------------------------------------------------------------------------
local CURVED = { type = "mesh_gradient", columns = 3, rows = 3,
	colors = { "#FF0000", "#FFD400", "#00C853", "#2962FF", "#FFFFFF", "#AA00FF", "#00E5FF", "#FF4081", "#000000" },
	points = { { 0, 0 }, { 0.5, 0 }, { 1, 0 }, { 0, 0.5 }, { position = { 0.62, 0.4 }, rightHandle = { 0.28, -0.2 } }, { 1, 0.5 }, { 0, 1 }, { 0.5, 1 }, { 1, 1 } } }
local SOFT = { type = "mesh_gradient", columns = 2, rows = 2, colors = { "#3366FF", "#3366FF", "#FF9933", "#FF9933" } }
local HALF = U.deep_copy(CURVED)
HALF.opacity = 0.5
local DENTED = U.deep_copy(CURVED)
DENTED.points[2] = { 0.5, 0.2 }
local function random_mesh(seed: number, n: number): any
	local cols = {}
	for i = 1, n * n do
		cols[i] = string.format("#%06X", ((i * 2654435761 + seed * 40503) % 4294967296) % 16777216)
	end
	return { type = "mesh_gradient", columns = n, rows = n, colors = cols }
end
local function frame(children, w, h)
	return { version = "2.26", children = { { type = "frame", id = "f", name = "Screen", width = w or 1600, height = h or 1200, layout = "none", children = children } } }
end
local function rect(id, x, y, w, h, fill, extra)
	local r = { type = "rectangle", id = id, x = x, y = y, width = w, height = h, fill = U.deep_copy(fill) }
	for k, v in extra or {} do
		r[k] = v
	end
	return r
end
local function doc_of(file_fields)
	local d = DesignFile.fromDesignFile(U.deep_copy(file_fields))
	return L.stored(d)
end
local MAIN = frame({
	rect("a", 10, 10, 400, 300, CURVED),
	rect("b", 500, 10, 400, 300, CURVED, { rotation = 30 }),
	rect("c", 10, 400, 1000, 600, SOFT),
	rect("d", 1100, 400, 400, 300, DENTED),
	rect("e", 1100, 800, 300, 200, HALF),
})

-- what a document's meshes are, for the references: mkey -> { mesh, colors }
local function meshes_of(file_fields, into)
	into = into or {}
	local function walk(n)
		if type(n) ~= "table" then
			return
		end
		if n.type == "mesh_gradient" then
			local p = NScene.paint(n)
			if p then
				into[p.mkey] = p
			end
		end
		for _, v in n do
			if type(v) == "table" then
				walk(v)
			end
		end
	end
	walk(file_fields)
	return into
end

-- base64 and PNG size, for the references
local B64 = {}
for i, c in string.split("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/", "") do
	B64[string.byte(c)] = i - 1
end
local function b64_head(s: string, bytes: number): string
	local out = {}
	for i = 1, math.min(#s, math.ceil(bytes / 3) * 4), 4 do
		local a, b, c, d = string.byte(s, i, i + 3)
		local v = B64[a] * 262144 + B64[b] * 4096 + (B64[c] or 0) * 64 + (B64[d] or 0)
		table.insert(out, string.char(v // 65536, (v // 256) % 256, v % 256))
	end
	return table.concat(out)
end

-- Prints a result block for Python: the HTML's layers with references.
local function emit(label: string, html: string, mk: any, extra: string?)
	print(`BEGIN {label}`)
	if extra then
		print("INFO " .. extra)
	end
	local layers = 0
	for tag, body in string.gmatch(html, "/%*(mesh:[^*]*)%*/(%a[%w%-]*)") do
		layers += 1
	end
	-- each layer: its tag, then the PNG or the stand-in
	local seen = {}
	for tag, b64 in string.gmatch(html, "/%*(mesh:[^*]*)%*/url%(\"data:image/png;base64,([A-Za-z0-9+/=]+)\"") do
		print("LAYER " .. tag)
		print("PNG " .. b64)
		local mkey = string.match(tag, "^(mesh:%x+)")
		local key = tag
		if not seen[key] and mk[mkey] then
			seen[key] = true
			local head = b64_head(b64, 24)
			local w, h = string.unpack(">I4I4", head, 17)
			local p = mk[mkey]
			local colors = p.colors
			local op = tonumber(string.match(tag, "o([%d%.]+)"))
			if op then
				colors = {}
				for _, c in p.colors do
					table.insert(colors, { c[1], c[2], c[3], math.floor(c[4] * op + 0.5) })
				end
			end
			local ref = NMesh.raster(p.mesh, colors, w, h)
			print(`REF {w} {h} ` .. NMesh.base64(buffer.tostring(ref)))
		end
	end
	for tag in string.gmatch(html, "/%*(mesh:[^*]*!stand%-in)%*/linear%-gradient") do
		print("STAND " .. tag)
	end
	print(`COUNT {layers}`)
	print(`END {label}`)
end

local function report_line(MH): string
	local r = MH.last()
	if not r then
		return "none"
	end
	return string.format("layers=%d drawn=%d reduced=%d stand_ins=%d pixels=%d seconds=%.3f waited=%.3f yields=%d longest=%.3f yielding=%s notes=%s",
		r.layers, r.drawn, r.reduced, r.stand_ins, r.pixels, r.seconds, r.waited or 0, r.yields, r.longest, tostring(r.yielding), table.concat(r.notes, "|"))
end

local function fresh()
	reset()
	local Export = sload("engine/export")
	local MH = sload("engine/mesh_html")
	MH.use(fake)
	return Export, MH
end

-- the cases ----------------------------------------------------------------------------------------
local OPTS = { scaffold = true }
local mk = meshes_of(MAIN)
local main_doc = doc_of(MAIN)

if case == "all" or case == "control" then
	-- the old layer (lane 11 at e6e709d04): buffer-backed, so in the
	-- service it silently became a linear gradient
	reset()
	local Old = sload("engine/mesh_scene_old")
	local p = NScene.paint(U.deep_copy(CURVED))
	local css = Old.css(p, { w = 400, h = 300 })
	print("CONTROL old_service " .. (if string.find(css, "data:image/png", 1, true) then "png" else "no-png") .. " " .. string.sub(css, 1, 60))
	local OldN = require("./src_normal_old")
	local css2 = OldN.css(p, { w = 400, h = 300 })
	print("CONTROL old_normal " .. (if string.find(css2, "data:image/png", 1, true) then "png" else "no-png"))
	-- and the sandbox really has no buffer
	print("CONTROL buffer " .. tostring(BASE.buffer) .. " " .. tostring(rawget(BASE, "debug")) .. " " .. tostring(rawget(BASE, "loadstring")))
end

if case == "all" or case == "main" then
	local Export, MH = fresh()
	local t0 = #slices + 1
	local start = os.clock()
	local co = task(function()
		return Export.html(main_doc, nil, OPTS)
	end)
	run_all()
	local r = results[co]
	assert(r.ok, tostring(r.value))
	local most, n = slice_stats(t0)
	local cold = r.value
	emit("cold", cold, mk, string.format("slices=%d longest_slice=%.3f total=%.3f %s", n, most, os.clock() - start, report_line(MH)))
	-- warm: the same document again
	t0 = #slices + 1
	start = os.clock()
	co = task(function()
		return Export.html(main_doc, nil, OPTS)
	end)
	run_all()
	most, n = slice_stats(t0)
	print(string.format("WARM same=%s slices=%d longest_slice=%.3f total=%.3f %s", tostring(results[co].value == cold), n, most, os.clock() - start, report_line(MH)))
	-- cold again, modules reloaded (a service restart)
	local Export2, MH2 = fresh()
	co = task(function()
		return Export2.html(main_doc, nil, OPTS)
	end)
	run_all()
	print(string.format("RESTART same=%s %s", tostring(results[co].value == cold), report_line(MH2)))
	-- a caller that can't yield (not a task): within one slice, marked
	local Export3, MH3 = fresh()
	start = os.clock()
	local direct = Export3.html(main_doc, nil, OPTS)
	local took = os.clock() - start
	emit("nonyield", direct, mk, string.format("total=%.3f %s", took, report_line(MH3)))
end

if case == "all" or case == "interleave" then
	-- two exports at once, interleaving at every yield
	local other_design_file = frame({ rect("x", 0, 0, 600, 400, DENTED), rect("y", 0, 500, 500, 500, random_mesh(3, 4)) })
	local other = doc_of(other_design_file)
	local Export, MH = fresh()
	local solo_a = nil
	local co = task(function()
		return Export.html(main_doc, nil, OPTS)
	end)
	run_all()
	solo_a = results[co].value
	co = task(function()
		return Export.html(other, nil, OPTS)
	end)
	run_all()
	local solo_b = results[co].value
	local Export2, MH2 = fresh()
	local ca = task(function()
		return Export2.html(main_doc, nil, OPTS)
	end)
	local cb = task(function()
		return Export2.html(other, nil, OPTS)
	end)
	local t0 = #slices + 1
	run_all()
	local most, n = slice_stats(t0)
	print(string.format("INTERLEAVE a_same=%s b_same=%s slices=%d longest_slice=%.3f last_waited=%.3f", tostring(results[ca].value == solo_a), tostring(results[cb].value == solo_b), n, most, MH2.last().waited or -1))
	-- and with a third task that holds each of its turns 0.5 s (a busy
	-- service), its own-work budget 10 s and a wide clock cap: its turns
	-- aren't this export's work, so the same documents (counted on the
	-- clock, they'd pass the 10 s and give stand-ins)
	local Export3, MH3 = fresh()
	MH3.TOTAL_SECONDS = 10
	MH3.WALL_SECONDS = 120
	local ca3 = task(function()
		return Export3.html(main_doc, nil, OPTS)
	end)
	local cb3 = task(function()
		return Export3.html(other, nil, OPTS)
	end)
	task(function()
		while not (results[ca3] and results[cb3]) do
			local t = os.clock()
			while os.clock() - t < 0.5 do
			end
			fake.sleep(0):await()
		end
	end)
	local w0 = os.clock()
	run_all()
	print(string.format("BUSY a_same=%s b_same=%s wall=%.3f last_waited=%.3f %s", tostring(results[ca3].value == solo_a), tostring(results[cb3].value == solo_b), os.clock() - w0, MH3.last().waited or -1, report_line(MH3)))
end

local function counts(MH): string
	local r = MH.last()
	return if r then string.format("layers=%d drawn=%d reduced=%d stand_ins=%d pixels=%d", r.layers, r.drawn, r.reduced, r.stand_ins, r.pixels) else "none"
end

if case == "all" or case == "suspend" then
	-- Export.html itself awaiting (as lane 12's image_crop.doc_links may,
	-- through engine/images) in both runs, with another document exporting
	-- meanwhile at another scale and budget: each the document it gives alone
	local other_design_file = frame({ rect("x", 0, 0, 600, 400, DENTED), rect("y", 0, 500, 500, 500, random_mesh(3, 4)) })
	local other = doc_of(other_design_file)
	local OA = { scaffold = true, mesh_scale = 1 }
	local OB = { scaffold = true, mesh_scale = 3, mesh_pixels = 60000 }
	local function solo(doc, opts)
		local Export, MH = fresh()
		local co = task(function()
			local html = Export.html(doc, nil, opts)
			return { html = html, rep = counts(MH) }
		end)
		run_all()
		return results[co].value
	end
	local sa, sb = solo(main_doc, OA), solo(other, OB)
	print("SUSPEND_SOLO a " .. sa.rep)
	print("SUSPEND_SOLO b " .. sb.rep)
	-- the same, with Scene.items (called by both runs) awaiting first
	local function suspending(fail: { [string]: number }?)
		local Export, MH = fresh()
		local Scene = sload("engine/scene")
		local items = Scene.items
		local log, label, calls = {}, setmetatable({}, { __mode = "k" }), {}
		Scene.items = function(...)
			local who = label[coroutine.running()] or "?"
			calls[who] = (calls[who] or 0) + 1
			local step = tostring(if MH.step then MH.step() else "n/a")
			table.insert(log, who .. ":" .. step)
			fake.sleep(0):await()
			if fail and fail[who] == calls[who] then
				error("hook failed in pass " .. calls[who] .. " (" .. step .. ") of " .. who, 0)
			end
			return items(...)
		end
		local function start(who, doc, opts)
			return task(function()
				label[coroutine.running()] = who
				local html = Export.html(doc, nil, opts)
				return { html = html, rep = counts(MH) }
			end)
		end
		return Export, MH, log, start
	end
	local function steps(log, who)
		local c, f = 0, 0
		for _, e in log do
			if e == who .. ":collect" then
				c += 1
			elseif e == who .. ":final" then
				f += 1
			end
		end
		return c, f
	end
	local function interleaved(log)
		-- B suspended between A's collect and final suspensions
		local first_a, last_a, any_b = nil, nil, false
		for i, e in log do
			if string.sub(e, 1, 2) == "A:" then
				first_a = first_a or i
				last_a = i
			end
		end
		for i, e in log do
			if string.sub(e, 1, 2) == "B:" and first_a and i > first_a and i < last_a then
				any_b = true
			end
		end
		return any_b
	end
	local _, MH1, log, start = suspending()
	local ca, cb = start("A", main_doc, OA), start("B", other, OB)
	local t0 = #slices + 1
	run_all()
	local most = slice_stats(t0)
	local ra, rb = results[ca], results[cb]
	local ac, af = steps(log, "A")
	local bc, bf = steps(log, "B")
	local leak = string.find(ra.value.html, "*/none", 1, true) or string.find(rb.value.html, "*/none", 1, true)
	print(string.format("SUSPEND a_ok=%s b_ok=%s a_same=%s b_same=%s a_rep_same=%s b_rep_same=%s a_collect=%d a_final=%d b_collect=%d b_final=%d interleaved=%s placeholder=%s longest_slice=%.3f",
		tostring(ra.ok), tostring(rb.ok), tostring(ra.value.html == sa.html), tostring(rb.value.html == sb.html),
		tostring(ra.value.rep == sa.rep), tostring(rb.value.rep == sb.rep), ac, af, bc, bf, tostring(interleaved(log)), tostring(leak ~= nil), most))
	print("SUSPEND_LOG " .. table.concat(log, ","))
	print("SUSPEND_REP a " .. ra.value.rep)
	print("SUSPEND_REP b " .. rb.value.rep)
	emit("susp_a", ra.value.html, mk, ra.value.rep)
	emit("susp_b", rb.value.html, meshes_of(other_design_file), rb.value.rep)
	-- a hook that fails in the first run only (after awaiting), while B
	-- exports: A's error reaches its caller, B is untouched, and the next
	-- export in A's place is whole
	local _, MH2, log2, start2 = suspending({ A = 1 })
	local ea, eb = start2("A", main_doc, OA), start2("B", other, OB)
	run_all()
	local again = start2("C", main_doc, OA)
	run_all()
	print(string.format("FIRSTFAIL a_ok=%s a_err=%s b_same=%s next_same=%s",
		tostring(results[ea].ok), string.gsub(tostring(results[ea].value), " ", "_"), tostring(results[eb].ok and results[eb].value.html == sb.html),
		tostring(results[again].ok and results[again].value.html == sa.html)))
	-- and one that fails in the final run only
	local _, MH3, log3, start3 = suspending({ A = 2 })
	local fa, fb = start3("A", main_doc, OA), start3("B", other, OB)
	run_all()
	print(string.format("FINALFAIL a_ok=%s a_err=%s b_same=%s",
		tostring(results[fa].ok), string.gsub(tostring(results[fa].value), " ", "_"), tostring(results[fb].ok and results[fb].value.html == sb.html)))
end

if case == "all" or case == "errors" then
	-- a layer whose drawing fails (as out of memory would): a stand-in, said
	local Export, MH = fresh()
	local hits = 0
	MH.probe = function(ctx)
		if ctx.mode == "render" then
			hits += 1
			if hits == 3 then
				error("simulated failure while drawing")
			end
		end
	end
	local co = task(function()
		return Export.html(main_doc, nil, OPTS)
	end)
	run_all()
	MH.probe = nil
	emit("error", results[co].value, mk, report_line(MH))
	-- past the export's time: stand-ins, said
	local Export2, MH2 = fresh()
	MH2.TOTAL_SECONDS = 0.02
	MH2.COST = 1e-9 -- (so the plan doesn't shrink first)
	co = task(function()
		return Export2.html(main_doc, nil, OPTS)
	end)
	run_all()
	emit("timeout", results[co].value, mk, report_line(MH2))
	-- an Export.html that fails (after its layers): the error, not a stand-in
	local _, MH3 = fresh()
	local failing = MH3.wrap(function(doc, ids, opts)
		local css = MH3.css(NScene.paint(U.deep_copy(CURVED)), { w = 100, h = 80 })
		error("export failed here " .. #css)
	end)
	co = task(function()
		return failing(main_doc, nil, OPTS)
	end)
	run_all()
	print("BADDOC ok=" .. tostring(results[co].ok) .. " " .. string.sub(tostring(results[co].value), 1, 80))
end

if case == "all" or case == "budget" then
	-- opts: a small pixel budget: layers shrink together, marked
	local Export, MH = fresh()
	local co = task(function()
		return Export.html(main_doc, nil, { scaffold = true, mesh_pixels = 30000 })
	end)
	run_all()
	emit("budget", results[co].value, mk, report_line(MH))
	-- many meshes: more than the layer limit and the floors' pixels
	local kids = {}
	for i = 1, 300 do
		table.insert(kids, rect("m" .. i, (i % 20) * 60, (i // 20) * 60, 50, 50, random_mesh(i, 2)))
	end
	local many_design_file = frame(kids, 1300, 1000)
	local many = doc_of(many_design_file)
	local mk2 = meshes_of(many_design_file)
	local Export2, MH2 = fresh()
	local t0 = #slices + 1
	local start = os.clock()
	co = task(function()
		return Export2.html(many, nil, OPTS)
	end)
	run_all()
	local most, n = slice_stats(t0)
	emit("many", results[co].value, mk2, string.format("slices=%d longest_slice=%.3f total=%.3f %s", n, most, os.clock() - start, report_line(MH2)))
	local Export3, MH3 = fresh()
	co = task(function()
		return Export3.html(many, nil, { scaffold = true, mesh_pixels = 4096 })
	end)
	run_all()
	print("FLOORS " .. report_line(MH3))
	-- overrides out of range: scale 100 -> 8, pixels 1e12 -> 16 Mpx, NaN ignored
	local Export4, MH4 = fresh()
	co = task(function()
		return Export4.html(main_doc, nil, { scaffold = true, mesh_scale = 100, mesh_pixels = 1e12 })
	end)
	run_all()
	emit("override", results[co].value, mk, report_line(MH4))
	local Export5, MH5 = fresh()
	co = task(function()
		return Export5.html(main_doc, nil, { scaffold = true, mesh_scale = 0 / 0, mesh_pixels = -5 })
	end)
	run_all()
	print("NAN same_as_default=" .. tostring(results[co].value ~= nil) .. " " .. report_line(MH5))
end

if case == "all" or case == "stress" then
	-- a 16x16 random mesh over a big box, and five documents in a row
	local big_design_file = frame({ rect("g", 0, 0, 1200, 900, random_mesh(7, 16)) })
	local big = doc_of(big_design_file)
	local Export, MH = fresh()
	local peak = 0
	MH.probe = function()
		peak = math.max(peak, gcinfo())
	end
	local t0 = #slices + 1
	local start = os.clock()
	local co = task(function()
		return Export.html(big, nil, OPTS)
	end)
	run_all()
	MH.probe = nil
	local most, n = slice_stats(t0)
	emit("big", results[co].value, meshes_of(big_design_file), string.format("slices=%d longest_slice=%.3f total=%.3f heap_peak_kb=%d %s", n, most, os.clock() - start, peak, report_line(MH)))
	local cache_most = 0
	for i = 1, 5 do
		local file_fields = frame({ rect("s" .. i, 0, 0, 800, 600, random_mesh(100 + i, 5)), rect("t" .. i, 0, 700, 600, 400, CURVED) })
		local d = doc_of(file_fields)
		co = task(function()
			return Export.html(d, nil, OPTS)
		end)
		run_all()
		assert(results[co].ok, tostring(results[co].value))
		cache_most = math.max(cache_most, MH.kept_bytes())
	end
	local most2 = slice_stats(t0)
	print(string.format("SEQUENCE cache_bytes_max=%d cache_limit=%d longest_slice=%.3f", cache_most, MH.CACHE_BYTES, most2))
end
print("DONE")
