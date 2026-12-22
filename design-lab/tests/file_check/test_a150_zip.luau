--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Audit 150: a project ZIP round trip of what a design project depends on
-- beyond pictures and fonts: linked libraries (lane 14), scripts (lane 16,
-- held), shaders (lane 15) and motion (lane 23's timeline, kept beside the
-- Design). Save, reopen the copy on a fresh database, save again: references,
-- companion bytes, held state and editable motion survive, or the check names
-- the gap before the save. No imported script runs: every code entry point is
-- replaced by a trap for the whole file.
local Designs = require("./engine/designs")
local Images = require("./engine/images")
local Project = require("./engine/design_project")
local Check = require("./engine/design_file_check")
local Text = require("./engine/text")
local J = require("./engine/json")
local okC, Code = pcall(function() return require("./engine/code_node") end)
local okT, Timeline = pcall(function() return require("./tab/timeline") end)
local z = { json = { encode = J.encode, decode = J.decode } }
Text.use(function(s: string, o: any)
	return #s * o.size * 0.55, o.line_height
end)

local passed, failed = 0, 0
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. what)
	end
end

-- held-state safety: nothing may run imported code
local ran = {}
if okC and type(Code) == "table" then
	for _, f in { "execute", "try", "render", "refresh", "release" } do
		if type(Code[f]) == "function" then
			Code[f] = function(...)
				table.insert(ran, f)
				return false
			end
		end
	end
end

local function bind(d: any)
	return Images.links(d.did)
end
local function shader(name: string)
	return "still:" .. name
end
local function find(nodes: any, id: string): any
	for _, n in nodes or {} do
		if type(n) == "table" then
			if n.id == id then
				return n
			end
			local hit = find(n.children, id)
			if hit then
				return hit
			end
		end
	end
	return nil
end
local function find_by(nodes: any, f: (any) -> boolean): any
	for _, n in nodes or {} do
		if type(n) == "table" then
			if f(n) then
				return n
			end
			local hit = find_by(n.children, f)
			if hit then
				return hit
			end
		end
	end
	return nil
end
local function dep(c: any, kind: string, ref: string): any
	for _, e in (c and c.deps) or {} do
		if e.kind == kind and e.ref == ref then
			return e
		end
	end
	return nil
end
local function asset(r: any, name: string): any
	for _, a in r.assets or {} do
		if a.name == name then
			return a
		end
	end
	return nil
end
local function blocks(r: any, key: string): boolean
	return table.find((r.check and r.check.summary and r.check.summary.blocking) or {}, key) ~= nil
end
local MKEY = "motion:timeline"
local function warned(r: any, needle: string): boolean
	for _, w in r.warnings or {} do
		if string.find(string.lower(w), string.lower(needle), 1, true) then
			return true
		end
	end
	return false
end

local GLSL = "precision mediump float;\nuniform float u_speed;\nvoid main(){ gl_FragColor = vec4(u_speed); }\n"
local JS = "// @schema {\"n\":{\"type\":\"number\"}}\nexport default function (w, h, p) { return [] }\n"
local function source(extra: any?): any
	local doc = {
		version = "2.6",
		imports = { ui = ("./ui.lib" .. SavedNames.EXT) },
		children = { { type = "frame", id = "page", width = 400, height = 300, children = {
			{ type = "ref", id = "btn", ref = "ui:button", x = 8, y = 8 },
			{ type = "script", id = "plot", scriptUri = "scripts/plot.js", x = 0, y = 60, width = 120, height = 80, inputs = { n = 3 } },
			{ type = "rectangle", id = "wave", x = 140, y = 60, width = 60, height = 60,
				fill = { type = "shader", url = "shaders/wave.glsl", uniforms = { u_speed = 2 } } },
			{ type = "rectangle", id = "mover", x = 220, y = 60, width = 20, height = 20, fill = "#ff0000" },
		} } },
	}
	for k, v in extra or {} do
		doc[k] = v
	end
	return doc
end
local FILES = { { url = "scripts/plot.js", data = JS }, { url = "shaders/wave.glsl", data = GLSL } }
local TL = { v = 1, duration = 1200, loop = false, ease = "inOut",
	tracks = { mover = { x = { { t = 0, v = -40, ease = "out" }, { t = 600, v = 0, ease = { 0.2, 0, 0.4, 1 } } },
		opacity = { { t = 0, v = 0 }, { t = 1200, v = 1, ease = "step" } } } } }

local function open(label: string, text: string, assets: any): (any, any)
	local r = Project.import(z, { format = SavedNames.KEY, text = text, name = label, assets = assets }, J.decode(text), shader, bind)
	return Designs.get(r.did), r
end
local function timeline(did: string): any
	Designs.sql.exec("CREATE TABLE IF NOT EXISTS design_timeline (did TEXT PRIMARY KEY, data TEXT NOT NULL, updated INTEGER NOT NULL)")
	local row = Designs.sql.query("SELECT data FROM design_timeline WHERE did = ?", { did })[1]
	return row and J.decode(row.data)
end
local function set_timeline(did: string, data: any)
	Designs.sql.exec("CREATE TABLE IF NOT EXISTS design_timeline (did TEXT PRIMARY KEY, data TEXT NOT NULL, updated INTEGER NOT NULL)")
	Designs.sql.exec("INSERT OR REPLACE INTO design_timeline (did, data, updated) VALUES (?, ?, ?)",
		{ did, if type(data) == "string" then data else J.encode(data), os.time() })
end
local version = 0
local function edit(d: any)
	version += 1
	d.doc.children[1].x = version -- an edit: the rebuild path, not the original text
	d.version = version
end
local function save(d: any, archive: boolean?): any
	edit(d)
	return Project.export(z, d, archive ~= false, nil)
end
local function zip_assets(r: any): any
	local out = {}
	for _, a in r.assets or {} do
		table.insert(out, { url = a.name, data = a.text, key = a.key })
	end
	return out
end
local function companion(r: any): any
	local a = asset(r, Check.MOTION_FILE or "zeron-motion.json")
	return a and J.decode(a.text)
end
-- The motion fields that play, compared on the timeline codec's own terms.
local function same_motion(a: any, b: any): boolean
	if not okT then
		return J.encode(a) == J.encode(b)
	end
	return Timeline.encode(Timeline.normalize(a)) == Timeline.encode(Timeline.normalize(b))
end
local function held(design: any, tag: string)
	local n = find(design.doc.children, "plot")
	local c = n and n.code
	if okC and type(Code) == "table" and type(Code.design_file_code) == "function" then
		check(type(c) == "table" and c.held == true, `{tag}: the script node is held (inert) until the person approves it`)
		-- an inert card at most (lane 16's placeholder reads "Not run"), never script output
		local status = find_by(n and n.children, function(x)
			return x.name == "status"
		end)
		check(n and (n.children == nil or (status ~= nil and status.content == "Not run")), `{tag}: no drawn output from the script`)
	else
		check(n ~= nil, `{tag}: the script node is kept`)
	end
end

check(okT and type(Timeline.normalize) == "function", "the assembled plugin has lane 23's timeline codec")

-- ── control: a design without motion is copied exactly as before ─────────
do
	local ctext = J.encode({ version = "2.6", children = { { type = "frame", id = "c", width = 10, height = 10 } } })
	local c = open("control", ctext, {})
	check(timeline(c.did) == nil, "control: importing makes no timeline")
	local untouched = Project.export(z, c, false, nil)
	check(untouched.text == ctext, "control: an untouched design file is written back byte for byte")
	check(dep(untouched.check, "motion", "timeline") == nil, "control: no motion entry in the check")
	local zc = save(c, true)
	check(companion(zc) == nil and not string.find(zc.text, "motion", 1, true), "control: a ZIP has no motion file and no motion key")
	Designs._fresh()
	local c2 = open("control reopened", zc.text, zip_assets(zc))
	check(timeline(c2.did) == nil and Check.allows(Project.export(z, c2, true, nil).check) ~= nil, "control: reopened on a fresh database, still no motion")
end

-- ── the project ───────────────────────────────────────────────────────────
Designs._fresh()
local text = J.encode(source())
local d = open("a150", text, FILES)
set_timeline(d.did, TL)
held(d, "imported")

local function verify(r: any, tag: string)
	local out = J.decode(r.text)
	-- libraries: referenced, not in the ZIP, and the check says which
	check(type(out.imports) == "table" and out.imports.ui == ("./ui.lib" .. SavedNames.EXT), `{tag}: the library import is kept`)
	local btn = find(out.children, "btn")
	check(btn and btn.type == "ref" and btn.ref == "ui:button", `{tag}: the instance still refers to ui:button`)
	local lib = dep(r.check, "library", "ui")
	check(lib and lib.status == "unloaded" and lib.severity == "error" and lib.available == false,
		`{tag}: an unloaded library is named, not available here: {lib and lib.status}`)
	-- scripts
	local plot = find(out.children, "plot")
	check(plot and plot.type == "script" and plot.scriptUri == "scripts/plot.js", `{tag}: the script reference is kept`)
	check(plot and type(plot.inputs) == "table" and plot.inputs.n == 3, `{tag}: the script's inputs are kept`)
	check(plot and plot.children == nil, `{tag}: no generated children are written for the script`)
	local js = asset(r, "scripts/plot.js")
	check(js and js.text == JS, `{tag}: the ZIP carries the script's exact bytes`)
	local sd = dep(r.check, "script", "scripts/plot.js")
	check(sd and sd.status == "bundled", `{tag}: the check counts the script as bundled`)
	-- shaders
	local wave = find(out.children, "wave")
	local f = wave and wave.fill
	check(type(f) == "table" and f.type == "shader" and f.url == "shaders/wave.glsl", `{tag}: the shader fill is a shader again, not its still`)
	check(type(f) == "table" and type(f.uniforms) == "table" and f.uniforms.u_speed == 2, `{tag}: the shader's uniforms are kept`)
	local gl = asset(r, "shaders/wave.glsl")
	check(gl and gl.text == GLSL, `{tag}: the ZIP carries the shader's exact text`)
	local shd = dep(r.check, "shader", "shaders/wave.glsl")
	check(shd and shd.status == "bundled", `{tag}: the check counts the shader as bundled`)
	check(not string.find(r.text, "still:", 1, true), `{tag}: no preview still leaks into the document`)
	-- motion: editable tracks and timing, keyed by the copy's layer ids
	local m = companion(r)
	check(m and m.v == 1 and type(m.motion) == "table", `{tag}: the ZIP carries zeron-motion.json`)
	check(m and same_motion(m.motion, TL), `{tag}: tracks, keys, eases, duration and loop survive exactly`)
	for id in (m and type(m.motion) == "table" and m.motion.tracks) or {} do
		check(find(out.children, id) ~= nil, `{tag}: motion track {id} refers to a layer of the copy`)
	end
	check(type(out.zeron) == "table" and out.zeron.motion and same_motion(out.zeron.motion, TL),
		`{tag}: the rebuilt {SavedNames.EXT} carries the same motion under "zeron"`)
	local md = dep(r.check, "motion", "timeline")
	check(md and md.status == "bundled" and md.severity == "ok" and md.count == 1, `{tag}: the check lists the motion as carried`)
	return out
end

local zip1 = save(d)
verify(zip1, "first ZIP")
check(timeline(d.did) and same_motion(timeline(d.did), TL), "the original design's timeline is untouched by saving")

-- reopen on a fresh database (another machine: no library, no timeline table)
Designs._fresh()
local d2, r2 = open("a150 reopened", zip1.text, zip_assets(zip1))
held(d2, "reopened on a fresh database")
local t2 = timeline(d2.did)
check(t2 and same_motion(t2, TL), "reopened: the timeline is restored beside the new design")
for id in (t2 and t2.tracks) or {} do
	check(find(d2.doc.children, id) ~= nil, `reopened: track {id} refers to a layer of the new design`)
end
check(d2.doc.motion == nil and d2.doc.zeron == nil, "reopened: the Design itself holds no motion (it lives beside it)")
check(not warned(r2, "motion"), "reopened: no motion warning")
local zip2 = save(d2)
verify(zip2, "second ZIP")

-- a timeline-only change after a cached export is not served from the cache
do
	local before = Project.export(z, d2, true, nil)
	local changed = J.decode(J.encode(TL))
	changed.duration = 2400
	set_timeline(d2.did, changed)
	local after = Project.export(z, d2, true, nil) -- d2.version unchanged
	check(companion(before).motion.duration == 1200 and companion(after).motion.duration == 2400,
		"a timeline-only change at the same version reaches the next export, not a cached one")
	set_timeline(d2.did, TL)
end

-- changed layer ids: the Lab renames a duplicate the file format id; motion follows the layer
do
	Designs._fresh()
	local dup = source()
	table.insert(dup.children, { type = "frame", id = "page2", x = 500, width = 100, height = 100, children = {
		{ type = "rectangle", id = "mover", x = 300, y = 7, width = 5, height = 5 } } })
	local dt = J.encode(dup)
	local dd = open("dup ids", dt, FILES)
	local second = find_by(dd.doc.children, function(n)
		return n.x == 300 and n.y == 7
	end)
	check(second ~= nil and second.id ~= "mover", `the Lab renames the second "mover": {second and second.id}`)
	set_timeline(dd.did, { v = 1, duration = 900, tracks = { [second and second.id or "?"] = { y = { { t = 0, v = 5 }, { t = 900, v = 50 } } },
		mover = { x = { { t = 0, v = 1 }, { t = 900, v = 2 } } } } })
	local r = save(dd)
	local out = J.decode(r.text)
	local m = companion(r).motion
	local back = find_by(out.children, function(n)
		return n.x == 300 and n.y == 7
	end)
	check(back and m.tracks[back.id] and m.tracks[back.id].y and m.tracks[back.id].y[2].v == 50,
		`changed ids: the renamed layer's track uses its id in the copy ({back and back.id})`)
	check(m.tracks.mover and m.tracks.mover.x and find(out.children, "mover").x == 220, "changed ids: the first layer keeps its own track")
	Designs._fresh()
	local dr = open("dup reopened", r.text, zip_assets(r))
	local t = timeline(dr.did)
	local again = find_by(dr.doc.children, function(n)
		return n.x == 300 and n.y == 7
	end)
	check(t and again and t.tracks[again.id] and t.tracks[again.id].y[2].v == 50, "changed ids: after reopening, the track still moves the same layer")
	local first = find_by(dr.doc.children, function(n)
		return n.x == 220 and n.y == 60
	end)
	check(t and first and t.tracks[first.id] and t.tracks[first.id].x[2].v == 2, "changed ids: and the other layer keeps its own")
end

-- corrupt or oversized motion never breaks an import or a save
do
	Designs._fresh()
	local plain = J.encode(source())
	local function with_file(data: string): any
		local a = table.clone(FILES)
		table.insert(a, { url = "zeron-motion.json", data = data })
		return a
	end
	local dc, rc = open("corrupt file", plain, with_file("{not json"))
	check(timeline(dc.did) == nil and warned(rc, "Motion in this file was not loaded"), "a corrupt motion file: no timeline, and the import says so")
	local big = '{"v":1,"motion":{"v":1,"pad":"' .. string.rep("x", 300000) .. '","tracks":{}}}'
	local db, rb = open("oversized file", plain, with_file(big))
	check(timeline(db.did) == nil and warned(rb, "more than"), "an oversized motion file: no timeline, and the import says why")
	local wild = source({ zeron = { motion = { v = 1, duration = 999999, loop = "yes", ease = "wobble", extra = { 1 },
		tracks = { mover = { opacity = { { t = -50, v = 7 }, { t = 99999999, v = -3 }, { t = "x" } }, spin = { { t = 0, v = 1 } } },
			[""] = 5, ghost = { x = { { t = 0, v = 1 } } } } } } })
	local dw, rw = open("wild values", J.encode(wild), FILES)
	local tw = timeline(dw.did)
	check(tw and tw.duration == 60000 and tw.loop == false and tw.ease == "out" and tw.extra == nil,
		"out-of-range timing is clamped by the timeline codec, unknown fields dropped")
	local op = tw and tw.tracks.mover and tw.tracks.mover.opacity
	check(op and #op == 2 and op[1].t == 0 and op[1].v == 1 and op[2].t == 60000 and op[2].v == 0, "keys are clamped and sorted, bad keys dropped")
	check(tw and tw.tracks.ghost == nil and warned(rw, "layers this file doesn't have"), "a track for a missing layer is dropped and named")
	check(dw.doc.zeron == nil and dw.doc.motion == nil, "wild values: the Design holds no motion")
	-- a corrupt stored timeline: the save names it, carries nothing, waits for the person
	set_timeline(dc.did, "garbage {")
	local rg = save(dc)
	local md = dep(rg.check, "motion", "timeline")
	check(md and md.status == "unreadable" and md.severity == "error" and blocks(rg, MKEY),
		`a corrupt stored timeline is reported before the save: {md and md.status}`)
	check(companion(rg) == nil and not string.find(rg.text, '"motion"', 1, true), "and nothing of it is written")
	check(warned(rg, "Motion not saved"), "and the save warns")
	set_timeline(dc.did, string.rep(" ", 300000))
	local ro = save(dc)
	local mo = dep(ro.check, "motion", "timeline")
	check(mo and mo.status == "unreadable" and string.find(mo.reason, "more than", 1, true), "an oversized stored timeline is reported with its size")
end

-- an untouched design file goes back byte for byte; newer motion is then an explicit loss
do
	Designs._fresh()
	local ftext = J.encode(source({ zeron = { motion = TL } }))
	local df = open("file with motion", ftext, FILES)
	check(timeline(df.did) and same_motion(timeline(df.did), TL), "a .the format's own motion is loaded beside the design")
	local u = Project.export(z, df, false, nil)
	check(u.text == ftext, "untouched: the design file is written back unchanged")
	local um = dep(u.check, "motion", "timeline")
	check(um and um.status == "bundled" and um.severity == "ok" and not blocks(u, MKEY), "untouched: its motion is still the file's, nothing lost")
	local newer = J.decode(J.encode(TL))
	newer.duration = 3000
	set_timeline(df.did, newer)
	local u2 = Project.export(z, df, false, nil)
	local lm = dep(u2.check, "motion", "timeline")
	check(u2.text == ftext, "newer motion: the untouched design file is still not rewritten")
	check(lm and lm.status == "omitted" and lm.severity == "error" and blocks(u2, MKEY) and warned(u2, "Motion not saved"),
		`newer motion: the loss is named before the save: {lm and lm.status}`)
	local uz = Project.export(z, df, true, nil)
	check(uz.text == ftext and companion(uz) and companion(uz).motion.duration == 3000 and dep(uz.check, "motion", "timeline").status == "bundled",
		"newer motion: a project ZIP keeps the design file unchanged and carries the motion beside it")
	Check.repair(z, df, { action = "accept", dep = Check.MOTION_KEY or "motion:timeline" })
	local ua = Project.export(z, df, false, nil)
	check(dep(ua.check, "motion", "timeline").accepted == true and not blocks(ua, MKEY), "the person can accept the loss, which then no longer blocks")

	-- reloading from disk is tested through lane 03's file_reload in test_a150_reload.luau
end

-- a library present in this Lab is still missing from the ZIP: said before export
do
	Designs._fresh()
	local dl = open("materialized", J.encode(source()), FILES)
	local lid = (SavedNames.KEY .. "-ui")
	if type(dl.doc.libraries) ~= "table" or type(dl.doc.libraries[lid]) ~= "table" then
		print("  a150: materialized library skipped (no lane 14 library records)")
	else
		dl.doc.libraries[lid].missing = nil
		dl.doc.libraries[lid].rev = 1
		table.insert(dl.doc.children, { type = "frame", id = "lib~ui", enabled = false, locked = true, linked = { lid = lid, rev = 1 },
			children = { { type = "frame", id = "ui:button", width = 80, height = 24, reusable = true } } })
		local rp = save(dl, false)
		local lp = dep(rp.check, "library", "ui")
		check(lp and lp.status == "linked" and lp.severity == "ok" and lp.available == true, "materialized library in a design file: linked, available here")
		local rz = save(dl, true)
		local out = J.decode(rz.text)
		check(find(out.children, "ui:button") == nil and find(out.children, "lib~ui") == nil, "materialized library: its hidden root is not written as a page")
		local lz = dep(rz.check, "library", "ui")
		local packed = false
		for _, a in rz.assets or {} do
			packed = packed or string.find(a.name, ("ui.lib" .. SavedNames.EXT), 1, true) ~= nil
		end
		check(not packed and lz and lz.status == "local" and lz.severity == "error" and lz.available == true and blocks(rz, "library:ui"),
			`materialized library in a ZIP: available here but not in the ZIP, named before export ({lz and lz.status}/{lz and lz.severity})`)
		local man = asset(rz, "zeron-dependencies.json")
		local listed = nil
		for _, e in (man and J.decode(man.text).dependencies) or (man and J.decode(man.text).deps) or {} do
			if e.kind == "library" then
				listed = e
			end
		end
		check(listed and listed.status == "local" and listed.available == true, "the ZIP's manifest records the library as local to the Lab")
		local Deps = require("./engine/design_file_deps")
		check(lz and string.find(Deps.describe(lz), "not in the project ZIP", 1, true), "the line shown says it isn't in the ZIP")
	end
end

check(#ran == 0, `no imported code ran (calls: {table.concat(ran, ",")})`)
print(`a150 zip: {passed} passed, {failed} failed`)
