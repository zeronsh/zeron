--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Audit 150 follow-up: motion through a reload from disk, along the real
-- path: lane 03's file_reload (engine/file_link with lane 26's delta) imports
-- the file into a temporary design and moves motion from exactly that design
-- (design_file_check.motion_reload), and lane 23's design_timeline tool
-- (engine/animation) reads and edits the timeline as an agent would.
-- Every SQL statement is an await in the real engine: here each one can
-- yield, so two reloads of identical text with different motion companions
-- run interleaved in many orders. Also: a reload that fails before or after
-- planning, a move that fails, motion deleted here vs changed in the file,
-- unreadable or missing motion vs an explicit `false`, layers whose Lab ids
-- change on every import, faults at the temporary design's two writes and
-- records that disagree with its row, a commit that raises, a lane 23 edit
-- landing between the reload's read and write, and undo/redo of a reload
-- (changed ids, edits made since, after a restart, a dropped redo branch).
-- No imported code runs.
local Designs = require("./engine/designs")
local Images = require("./engine/images")
local Project = require("./engine/design_project")
local Check = require("./engine/design_file_check")
local Text = require("./engine/text")
local J = require("./engine/json")
local okF, FileLink = pcall(function() return require("./engine/file_link") end)
local okT, Timeline = pcall(function() return require("./tab/timeline") end)
local okA, Animation = pcall(function() return require("./engine/animation") end)
local okC, Code = pcall(function() return require("./engine/code_node") end)
if not (okF and type(FileLink) == "table" and type(FileLink.install) == "function") or not okT or not okA or type(Check.motion_reload) ~= "function" then
	print("a150 reload: skipped (needs lane 03 file_link, lane 23 timeline and animation, and design_file_check.motion_reload)")
	return
end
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
local notes = {}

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

local function await(v: any): any
	return { await = function()
		return v
	end }
end
local z = {
	json = { encode = J.encode, decode = J.decode },
	sleep = function()
		return await(nil)
	end,
	db = {
		exec = function(q: string, a: any)
			return { await = function()
				return Designs.sql.exec(q, a)
			end }
		end,
		query = function(q: string, a: any)
			return { await = function()
				return Designs.sql.query(q, a)
			end }
		end,
	},
}
local fail_links = false
local links_failed = 0
local Img = setmetatable({
	key = function(text: string, yield: any)
		if yield then
			yield()
		end
		return "k-" .. string.sub(Images.sha256(text), 1, 16)
	end,
	links = function(did: string)
		if fail_links then
			links_failed += 1
			error("picture links unavailable")
		end
		return Images.links(did)
	end,
}, { __index = Images })
local function shader(name: string)
	return "still:" .. name
end
local function bind(d: any)
	return Images.links(d.did)
end
local deps = {
	Designs = Designs,
	Files = require("./engine/files"),
	Images = Img,
	Library = {
		import = function(a: any)
			return Project.import(z, a, J.decode(a.text), shader, bind)
		end,
		export = function(d: any)
			return Project.export(z, d, false, nil)
		end,
	},
	TypeFonts = false,
}
FileLink.deps = deps
local serves = {}
FileLink.install({
	zeron = z,
	serve = function(name: string, f: any)
		serves[name] = f
	end,
	emit = function() end,
	held = function(did: string)
		return Designs.get(did)
	end,
	tell_changed = function() end,
})
local tool = Animation(z, Designs, Img, Timeline, function() end)

-- ── fixtures ──────────────────────────────────────────────────────────────
local function file_fields(extra_layers: any?): string
	local kids = {
		{ type = "rectangle", id = "mover", x = 10, y = 10, width = 20, height = 20, fill = "#ff0000" },
		{ type = "rectangle", id = "a/b", x = 40, y = 10, width = 20, height = 20, fill = "#00ff00" }, -- a new Lab id on every import
		{ type = "rectangle", id = "other", x = 70, y = 10, width = 20, height = 20, fill = "#0000ff" },
	}
	for _, l in extra_layers or {} do
		table.insert(kids, l)
	end
	return J.encode({ version = "2.6", children = { { type = "frame", id = "page", width = 200, height = 100, children = kids } } })
end
local TEXT = file_fields()
local function motion(duration: number, xend: number): any
	return { v = 1, duration = duration, loop = true, ease = "out", tracks = {
		mover = { x = { { t = 0, v = 0 }, { t = duration, v = xend } } },
		["a/b"] = { opacity = { { t = 0, v = 0 }, { t = duration, v = 1 } } },
	} }
end
local M0, MA, MB, M1 = motion(1000, 10), motion(1111, 11), motion(2222, 22), motion(3333, 33)
local function companion(m: any): any
	return { { url = "zeron-motion.json", data = J.encode({ v = 1, motion = m }) } }
end

local function open(label: string, text: string, assets: any): any
	local r = Project.import(z, { format = SavedNames.KEY, text = text, name = label, assets = assets }, J.decode(text), shader, bind)
	return Designs.get(r.did)
end
local function reload(did: string, text: string, assets: any): any
	return serves.file_reload({ did = did, text = text, assets = assets })
end
-- lane 23's tool: what an agent or the timeline panel sees
local function read(did: string): any
	return Timeline.decode(tool({ did = did }).data)
end
local function edit(did: string, f: (any) -> ())
	local cur = tool({ did = did })
	local doc = Timeline.decode(cur.data)
	f(doc)
	tool({ did = did, data = Timeline.encode(doc), expected = cur.revision })
end
local function lab_id(d: any, design_file_id: string): string?
	for _, n in d.doc.children[1].children do
		local st = n[SavedNames.KEY]
		if (type(st) == "table" and st.id == design_file_id) or (n.id == design_file_id and not (type(st) == "table" and st.id)) then
			return n.id
		end
	end
	return nil
end
local function stray(keep: { string }): number
	local n = 0
	local allowed = {}
	for _, did in keep do
		allowed[did] = true
	end
	for _, t in { "design_timeline", SavedNames.MOTION_TABLE, (SavedNames.MOTION_STEPS_TABLE) } do
		local ok, rows = pcall(Designs.sql.query, `SELECT did FROM {t}`)
		for _, row in (if ok then rows else {}) do
			n += if allowed[row.did] then 0 else 1
		end
	end
	return n
end
local function warned(r: any, needle: string): boolean
	for _, w in (r and r.warnings) or {} do
		if string.find(w, needle, 1, true) then
			return true
		end
	end
	return false
end
-- the design plays `want` (file-keyed) on its current layers
local function plays(d: any, want: any): boolean
	local got = read(d.did)
	if got.duration ~= want.duration then
		return false
	end
	for pid, tr in want.tracks do
		local id = lab_id(d, pid)
		local g = id and got.tracks[id]
		if not g then
			return false
		end
		for prop, keys in tr do
			if not g[prop] or g[prop][#g[prop]].v ~= keys[#keys].v then
				return false
			end
		end
	end
	return true
end

-- ── the delta is in: a reload says what it did with the motion ────────────
Designs._fresh()
do
	local a = open("probe", TEXT, companion(M0))
	local r = reload(a.did, TEXT, companion(MA))
	if type(r.motion) ~= "table" then
		print("a150 reload: skipped (lane 03 file_reload lacks lane 26's delta, reports/26-03-file_link-motion.patch)")
		return
	end
	check(plays(Designs.get(a.did), M0) == false and r.motion.status == "replaced" and plays(Designs.get(a.did), MA),
		`a reload takes the file's new motion: {r.motion.status}`)
	local before = lab_id(a, "a/b")
	check(before ~= nil and lab_id(Designs.get(a.did), "a/b") ~= nil, "the a/b layer exists before and after")
	check(stray({ a.did }) == 0, "no timeline or file record is left for the temporary design")
end

-- ── interleaved reloads: identical text, different companions, two designs ─
local function interleaved(schedule: (number) -> string): (any, any, any, any)
	Designs._fresh()
	local a = open("A", TEXT, companion(M0))
	local b = open("B", TEXT, companion(M0))
	local co = {
		A = coroutine.create(function()
			return reload(a.did, TEXT, companion(MA))
		end),
		B = coroutine.create(function()
			return reload(b.did, TEXT, companion(MB))
		end),
	}
	local res = {}
	Designs.on_sql = function()
		if coroutine.isyieldable() then
			coroutine.yield()
		end
	end
	local step = 0
	while coroutine.status(co.A) ~= "dead" or coroutine.status(co.B) ~= "dead" do
		step += 1
		local who = schedule(step)
		if coroutine.status(co[who]) == "dead" then
			who = if who == "A" then "B" else "A"
		end
		local ok, r = coroutine.resume(co[who])
		if not ok then
			Designs.on_sql = nil
			error(r)
		end
		if coroutine.status(co[who]) == "dead" then
			res[who] = r
		end
	end
	Designs.on_sql = nil
	return a, b, res.A, res.B
end
local schedules = {
	{ "alternate, A first", function(i) return if i % 2 == 1 then "A" else "B" end },
	{ "alternate, B first", function(i) return if i % 2 == 1 then "B" else "A" end },
}
for k = 1, 40, 3 do
	table.insert(schedules, { `A for {k} awaits, then B, then A`, function(i) return if i <= k then "A" else "B" end })
	table.insert(schedules, { `B for {k} awaits, then A, then B`, function(i) return if i <= k then "B" else "A" end })
end
for seed = 1, 12 do
	local state = seed * 7919
	table.insert(schedules, { `random order {seed}`, function()
		state = (state * 1103515245 + 12345) % 2147483648
		return if state % 2 == 0 then "A" else "B"
	end })
end
local mixed = 0
for _, s in schedules do
	local a, b, ra, rb = interleaved(s[2])
	local ok = plays(Designs.get(a.did), MA) and plays(Designs.get(b.did), MB)
		and ra.motion.status == "replaced" and rb.motion.status == "replaced" and stray({ a.did, b.did }) == 0
	mixed += if ok then 0 else 1
	check(ok, `interleaved ({s[1]}): A plays A's companion, B plays B's, nothing left behind ({ra.motion.status}/{rb.motion.status})`)
end
table.insert(notes, `{#schedules} interleavings of two reloads with identical text, {mixed} mixed up`)

-- ── a reload that fails changes no motion ─────────────────────────────────
do
	Designs._fresh()
	local a = open("fail late", TEXT, companion(M0))
	local id_before = lab_id(a, "a/b")
	-- lane 09's store as file_link sees it once 09's extension initialized it
	-- (`init` sets `hash`, file_link's gate since 03 ad6c1fb31); moving the
	-- font links fails, after the motion plan is made
	local fired = 0
	deps.TypeFonts = {
		hash = function(s: string): string return "h-" .. tostring(#s) end,
		links = function() return {} end,
		link = function() end,
		get = function() return nil end,
		move_links = function()
			fired += 1
			error("font links unavailable")
		end,
	}
	local ok, err = pcall(reload, a.did, TEXT, companion(M1))
	deps.TypeFonts = false
	check(fired == 1 and not ok and string.find(tostring(err), "font links unavailable", 1, true) ~= nil,
		`the injected font-link failure fires inside the reload and reaches the caller (fired {fired}, {tostring(err)})`)
	local d = Designs.get(a.did)
	check(not ok and plays(d, M0) and lab_id(d, "a/b") == id_before and stray({ a.did }) == 0,
		"a reload failing after the plan: the design and its motion are as before, nothing left behind")
	fail_links = true -- before the plan is made
	local lf0 = links_failed
	local ok2, err2 = pcall(reload, a.did, TEXT, companion(M1))
	fail_links = false
	check(links_failed > lf0 and string.find(tostring(err2), "picture links unavailable", 1, true) ~= nil,
		`the injected picture-link failure fires and reaches the caller ({tostring(err2)})`)
	check(not ok2 and plays(Designs.get(a.did), M0) and stray({ a.did }) == 0,
		"a reload failing before the plan: motion as before, the temporary design's rows removed")
	-- the move itself fails: the reload holds, the motion is as it was, and it says failed
	local armed, tripped = false, false
	Designs.on_sql = function(sql: string, params: any)
		if string.find(sql, ("UPDATE " .. SavedNames.PROJECTS_TABLE .. " SET did"), 1, true) then
			armed = true
		elseif armed and not tripped and string.find(sql, "UPDATE design_timeline SET data", 1, true) and params[3] == a.did then
			tripped = true
			error("disk full")
		end
	end
	local r = reload(a.did, TEXT, companion(M1))
	Designs.on_sql = nil
	check(tripped and r.motion.status == "failed" and warned(r, "Motion was not reloaded") and plays(Designs.get(a.did), M0),
		`a failed move is reported as failed, never replaced: {r.motion.status}`)
end

-- ── deleted here vs changed in the file; unreadable vs explicit none ──────
do
	Designs._fresh()
	local a = open("deleted here", TEXT, companion(M0))
	edit(a.did, function(doc) doc.tracks = {} end) -- every track deleted in the timeline panel
	local r = reload(a.did, TEXT, companion(M1))
	check(r.motion.status == "kept" and next(read(a.did).tracks) == nil and warned(r, "changed here"),
		`tracks deleted here are not brought back by a changed file: {r.motion.status}`)
	local b = open("row gone", TEXT, companion(M0))
	Designs.sql.exec("DELETE FROM design_timeline WHERE did = ?", { b.did })
	local rb = reload(b.did, TEXT, companion(M1))
	check(rb.motion.status == "kept" and next(read(b.did).tracks) == nil, "a timeline removed here stays removed")
	local c = open("in step", TEXT, companion(M0))
	local rc = reload(c.did, TEXT, companion(false))
	check(rc.motion.status == "cleared" and next(read(c.did).tracks) == nil, `a file that says it has no motion clears motion still as read: {rc.motion.status}`)
	local e = open("unreadable", TEXT, companion(M0))
	for _, bad in { { "missing motion", J.encode({ v = 1 }) }, { "motion not a timeline", J.encode({ v = 1, motion = "x" }) },
		{ "not JSON", "{oops" }, { "values out of range", J.encode({ v = 1, motion = { v = 1, tracks = { mover = { x = { { t = 0, v = 1e9 } } } } } }) } } do
		local re = reload(e.did, TEXT, { { url = "zeron-motion.json", data = bad[2] } })
		check(re.motion.status == "kept" and plays(Designs.get(e.did), M0) and warned(re, "not loaded") and stray({ a.did, b.did, c.did, e.did }) == 0,
			`{bad[1]} in the companion: the design's motion is kept and the reload says so ({re.motion.status})`)
	end
end

-- ── kept tracks follow layers whose Lab ids change ────────────────────────
do
	Designs._fresh()
	local a = open("edited here", file_fields({ { type = "rectangle", id = "gone", x = 100, y = 10, width = 5, height = 5 } }), companion(M0))
	local gone = lab_id(a, "gone")
	edit(a.did, function(doc)
		doc.duration = 4444
		doc.tracks[gone] = { y = { { t = 0, v = 1 }, { t = 4444, v = 2 } } }
	end)
	local old_ab = lab_id(a, "a/b")
	local r = reload(a.did, TEXT, companion(M1)) -- the file lost "gone"; a/b gets a new Lab id
	local d = Designs.get(a.did)
	local new_ab = lab_id(d, "a/b")
	local got = read(a.did)
	check(r.motion.status == "kept" and got.duration == 4444, "motion edited here is kept")
	check(new_ab ~= old_ab and got.tracks[new_ab] ~= nil and got.tracks[old_ab] == nil and r.motion.moved == 1,
		`the kept a/b track follows the layer to its new Lab id ({old_ab} -> {new_ab})`)
	check(got.tracks[lab_id(d, "mover")] ~= nil, "a track whose layer id did not change stays")
	check(got.tracks[gone] ~= nil and r.motion.orphaned == 1 and warned(r, "not in the reloaded file"),
		"a track whose layer the file no longer has is kept, counted and named")
end

-- ── the temporary design's record must agree with its row ─────────────────
-- Faults at the import's two writes for the temporary design (its timeline
-- row, its file record), and records that disagree with the row: never read
-- as "the file has no motion", the design's motion is kept and it says so.
local function tmp_of(params: any, did: string): string?
	return if type(params) == "table" and type(params[1]) == "string" and params[1] ~= did then params[1] else nil
end
do
	local faults = {
		{ "the row write fails", function(sql, params, did, st)
			if not st.once and (string.find(sql, "INSERT OR REPLACE INTO design_timeline", 1, true) or string.find(sql, "DELETE FROM design_timeline WHERE did = ?", 1, true))
				and tmp_of(params, did) and not string.find(sql, "AND data", 1, true) then
				st.once = true
				error("disk full")
			end
		end },
		{ "the final record write fails", function(sql, params, did, st)
			if string.find(sql, ("INSERT OR REPLACE INTO " .. SavedNames.MOTION_TABLE .. " "), 1, true) and tmp_of(params, did) and params[3] ~= "pending" and params[3] ~= "unreadable" then
				error("disk full")
			end
		end },
		{ "every record write fails", function(sql, params, did, st)
			if string.find(sql, ("INSERT OR REPLACE INTO " .. SavedNames.MOTION_TABLE .. " "), 1, true) and tmp_of(params, did) then
				error("disk full")
			end
		end },
		{ "both writes fail", function(sql, params, did, st)
			if (string.find(sql, ("INSERT OR REPLACE INTO " .. SavedNames.MOTION_TABLE .. " "), 1, true) or string.find(sql, "INSERT OR REPLACE INTO design_timeline", 1, true)
				or (string.find(sql, "DELETE FROM design_timeline WHERE did = ?", 1, true) and not string.find(sql, "AND data", 1, true))) and tmp_of(params, did) then
				error("disk full")
			end
		end },
		{ "the record write after the row fails, then its fallback", function(sql, params, did, st)
			if string.find(sql, ("INSERT OR REPLACE INTO " .. SavedNames.MOTION_TABLE .. " "), 1, true) and tmp_of(params, did) and params[3] ~= "pending" then
				error("disk full")
			end
		end },
	}
	local tamper = {
		{ "a record saying none beside a row", function(rec) rec.status, rec.hash = "none", "" end, true },
		{ "a record whose hash is not the row's", function(rec) rec.hash = string.rep("0", 64) end, true },
		{ "a record left pending", function(rec) rec.status = "pending" end, true },
		{ "a record of unknown status", function(rec) rec.status = "maybe" end, true },
		{ "no record at all", nil, true },
		{ "a record saying file without a row", function(rec) end, false },
	}
	for _, mode in { { "companion with motion", M1 }, { "companion saying none", false } } do
		for _, f in faults do
			Designs._fresh()
			local a = open("fault", TEXT, companion(M0))
			local st = {}
			Designs.on_sql = function(sql, params)
				f[2](sql, params, a.did, st)
			end
			local ok, r = pcall(reload, a.did, TEXT, companion(mode[2]))
			Designs.on_sql = nil
			local d = Designs.get(a.did)
			check(ok and r.motion.status == "kept" and plays(d, M0) and warned(r, "this design's motion was kept") and stray({ a.did }) == 0,
				`{mode[1]}, {f[1]}: the design's motion is kept and the reload says so ({if ok then r.motion.status else tostring(r)})`)
		end
		for _, t in tamper do
			Designs._fresh()
			local a = open("tamper", TEXT, companion(M0))
			local armed = false
			Designs.on_sql = function(sql, params)
				if string.find(sql, ("UPDATE " .. SavedNames.PROJECTS_TABLE .. " SET did"), 1, true) and not armed then
					armed = true -- the import into the temporary design is done
					local tmp = params[2]
					local rows = Designs.tables[SavedNames.MOTION_TABLE]
					for i = #rows, 1, -1 do
						if rows[i].did == tmp then
							if t[2] then
								t[2](rows[i])
							else
								table.remove(rows, i)
							end
						end
					end
					if t[3] and mode[2] == false then
						-- the file said none: a row beside its record is what disagrees
						table.insert(Designs.tables.design_timeline, { did = tmp, data = Timeline.encode(Timeline.normalize(M1)), updated = 0 })
					end
					if not t[3] then
						local tl = Designs.tables.design_timeline
						for i = #tl, 1, -1 do
							if tl[i].did == tmp then
								table.remove(tl, i)
							end
						end
						for _, rec in rows do
							if rec.did == tmp then
								rec.status, rec.hash = "file", string.rep("1", 64)
							end
						end
					end
				end
			end
			local r = reload(a.did, TEXT, companion(mode[2]))
			Designs.on_sql = nil
			check(armed and r.motion.status == "kept" and plays(Designs.get(a.did), M0) and warned(r, "could not be read back") and stray({ a.did }) == 0,
				`{mode[1]}, {t[1]}: inconsistent, the design's motion is kept ({r.motion.status})`)
		end
	end
	table.insert(notes, "import order: the file record is written \"pending\" first, then the row, then the final record")
end

-- ── a commit that raises: the temporary design's motion is cleaned up ─────
do
	Designs._fresh()
	local a = open("commit raises", TEXT, companion(M0))
	local changed = file_fields({ { type = "rectangle", id = "added", x = 120, y = 10, width = 5, height = 5 } })
	Designs.fail_commit = "database is locked"
	local ok, err = pcall(reload, a.did, changed, companion(M1))
	Designs.fail_commit = nil
	check(not ok and string.find(tostring(err), "database is locked", 1, true) ~= nil, "the commit's error reaches the caller")
	check(stray({ a.did }) == 0, "nothing is left for the temporary design when the commit raises")
	local row = Designs.sql.query("SELECT data FROM design_timeline WHERE did = ?", { a.did })[1]
	check(row ~= nil and Timeline.decode(row.data).duration == M0.duration, "the design's own motion is not moved when the commit raises")
end

-- ── a timeline edit landing while the reload moves motion ─────────────────
-- Lane 23's tool edits between the reload's read and its write (each SQL
-- statement is an await): the write is conditional, the edit stays.
local function agent_edit(did: string, duration: number)
	local cur = tool({ did = did })
	local doc = Timeline.decode(cur.data)
	doc.duration = duration
	tool({ did = did, data = Timeline.encode(doc), expected = cur.revision })
end
local function concurrent(where: string, here: boolean, text: string?): (any, any, boolean)
	Designs._fresh()
	local a = open("concurrent", TEXT, companion(M0))
	if here then
		edit(a.did, function(doc) doc.duration = 4444 end)
	end
	local armed, busy, hit = false, false, false
	Designs.on_sql = function(sql, params)
		if busy then
			return
		end
		if string.find(sql, ("UPDATE " .. SavedNames.PROJECTS_TABLE .. " SET did"), 1, true) then
			armed = true
		elseif armed and not hit then
			local fire = false
			if where == "write" then
				fire = (string.find(sql, "UPDATE design_timeline SET data", 1, true) ~= nil or string.find(sql, "INSERT OR IGNORE INTO design_timeline", 1, true) ~= nil
					or string.find(sql, "DELETE FROM design_timeline WHERE did = ? AND data", 1, true) ~= nil) and type(params) == "table" and (params[3] == a.did or params[1] == a.did)
			elseif where == "after read" then
				fire = string.find(sql, ("SELECT hash, status FROM " .. SavedNames.MOTION_TABLE), 1, true) ~= nil and type(params) == "table" and params[1] == a.did
			end
			if fire then
				hit, busy = true, true
				agent_edit(a.did, 5555)
				busy = false
			end
		end
	end
	local r = reload(a.did, text or TEXT, companion(M1))
	Designs.on_sql = nil
	return a, r, hit
end
for _, where in { "after read", "write" } do
	local a, r, hit = concurrent(where, false)
	check(hit and read(a.did).duration == 5555 and r.motion.status == "kept" and warned(r, "changed while the file reloaded"),
		`an edit landing {where == "write" and "just before the write" or "after the reload read the timeline"} stays ({r.motion.status}, {read(a.did).duration})`)
	local r2 = reload(a.did, TEXT, companion(M1))
	check(r2.motion.status == "kept" and read(a.did).duration == 5555, "the next reload still keeps that edit (its file record was not moved)")
end
do
	local a, r, hit = concurrent("write", true, file_fields({ { type = "rectangle", id = "added", x = 120, y = 10, width = 5, height = 5 } }))
	check(hit and read(a.did).duration == 5555 and r.motion.status == "kept" and warned(r, "changed again meanwhile"),
		`an edit landing while kept tracks follow their layers stays ({read(a.did).duration})`)
end
table.insert(notes, "concurrency is simulated: a lane 23 tool edit injected at the reload's await points; every reload write is conditional (UPDATE ... WHERE data = ?, INSERT OR IGNORE, DELETE ... WHERE data = ?) and read back")

-- ── undo and redo of a reload bring its motion back ───────────────────────
local events = {}
Check.install(z, function(name: string, e: any)
	if name == "timeline" then
		table.insert(events, e)
	end
end)
Check.install(z, nil) -- once only
local function undo(did: string): any
	return Designs.undo(Designs.get(did))
end
local function redo(did: string): any
	return Designs.redo(Designs.get(did))
end
local CHANGED = file_fields({ { type = "rectangle", id = "added", x = 120, y = 10, width = 5, height = 5 } }) -- a/b's Lab id changes with the document
do
	Designs._fresh()
	local a = open("undo", TEXT, companion(M0))
	local old_ab = lab_id(a, "a/b")
	local r = reload(a.did, CHANGED, companion(MA))
	local new_ab = lab_id(Designs.get(a.did), "a/b")
	check(r.motion.status == "replaced" and plays(Designs.get(a.did), MA) and new_ab ~= old_ab,
		`reloaded: the file's motion, a/b on a new Lab id ({old_ab} -> {new_ab})`)
	local n0 = #events
	local c = undo(a.did)
	local d = Designs.get(a.did)
	check(c and lab_id(d, "added") == nil and lab_id(d, "a/b") == old_ab, "undo of the reload brings back the layers and their ids")
	check(c and c.motion and c.motion.status == "restored" and plays(d, M0) and read(a.did).tracks[new_ab] == nil,
		`undo brings back the motion before the reload, on the old ids ({c and c.motion and c.motion.status})`)
	check(#events == n0 + 1 and events[#events].did == a.did, "an open timeline editor is told")
	local c2 = redo(a.did)
	check(c2 and c2.motion and c2.motion.status == "restored" and plays(Designs.get(a.did), MA) and read(a.did).tracks[old_ab] == nil,
		"redo brings back the file's motion on the new ids")
	-- after a restart: nothing in memory, the notes are in the database
	Designs._restart()
	local c3 = undo(a.did)
	check(c3 and c3.motion and c3.motion.status == "restored" and plays(Designs.get(a.did), M0), "undo after a restart brings back the motion before the reload")
	Designs._restart()
	local c4 = redo(a.did)
	check(c4 and c4.motion and c4.motion.status == "restored" and plays(Designs.get(a.did), MA), "redo after a restart brings back the file's motion")
	-- with the file record as it was: reloading the old file again takes its motion
	undo(a.did)
	local r5 = reload(a.did, TEXT, companion(M1))
	check(r5.motion.status == "replaced" and plays(Designs.get(a.did), M1),
		`after undo the file record is the one before the reload: a later reload is not blocked ({r5.motion.status})`)
end
do
	-- motion edited after the reload is kept through undo and redo, on the right ids
	Designs._fresh()
	local a = open("edited after", TEXT, companion(M0))
	local old_ab = lab_id(a, "a/b")
	reload(a.did, CHANGED, companion(MA))
	local new_ab = lab_id(Designs.get(a.did), "a/b")
	edit(a.did, function(doc) doc.duration = 7777 end)
	local c = undo(a.did)
	local got = read(a.did)
	check(c and c.motion and c.motion.status == "followed" and got.duration == 7777 and got.tracks[old_ab] ~= nil and got.tracks[new_ab] == nil,
		`undo keeps motion edited after the reload, its a/b track following back to {old_ab} ({c and c.motion and c.motion.status})`)
	local c2 = redo(a.did)
	got = read(a.did)
	check(c2 and c2.motion and c2.motion.status == "followed" and got.duration == 7777 and got.tracks[new_ab] ~= nil and got.tracks[old_ab] == nil,
		"redo keeps it too, the track following forward to the new id")
	-- an edit landing during the undo's write stays
	local busy, hit = false, false
	Designs.on_sql = function(sql, params)
		if not busy and not hit and string.find(sql, "UPDATE design_timeline SET data", 1, true) and type(params) == "table" and params[3] == a.did then
			hit, busy = true, true
			agent_edit(a.did, 8888)
			busy = false
		end
	end
	local c3 = undo(a.did)
	Designs.on_sql = nil
	check(hit and c3 and c3.motion and c3.motion.status == "kept" and read(a.did).duration == 8888, "an edit landing during undo's write stays")
end
do
	-- the redo branch is dropped: the old note never applies to the step that took its seq
	Designs._fresh()
	local a = open("branch", TEXT, companion(M0))
	reload(a.did, CHANGED, companion(MA))
	undo(a.did)
	check(plays(Designs.get(a.did), M0), "undone: motion as before the reload")
	local d = Designs.get(a.did)
	d.doc.children[1].children[1].x = 33
	local step = Designs.commit(d, "Move", "person") -- drops the redo branch; takes the reload's seq
	local c = undo(a.did)
	check(c and c.label == "Move" and c.motion == nil and plays(Designs.get(a.did), M0), "undo of the step that took the seq leaves motion alone")
	local notes_left = Designs.sql.query(("SELECT seq FROM " .. SavedNames.MOTION_STEPS_TABLE .. " WHERE did = ? AND seq = ?"), { a.did, step.seq })
	check(#notes_left == 0, "the dropped reload's note is removed")
	local c2 = redo(a.did)
	check(c2 and c2.motion == nil and plays(Designs.get(a.did), M0), "redo of it leaves motion alone too")
	-- a later reload takes that seq again: its own note applies
	undo(a.did)
	reload(a.did, CHANGED, companion(MB))
	check(plays(Designs.get(a.did), MB), "a second reload takes the file's motion")
	local c3 = undo(a.did)
	check(c3 and c3.motion and c3.motion.status == "restored" and plays(Designs.get(a.did), M0), "undo of the second reload goes back to the motion before it")
	-- a reload that does not change the Design makes no step and no note
	local n = #Designs.sql.query(("SELECT seq FROM " .. SavedNames.MOTION_STEPS_TABLE .. " WHERE did = ?"), { a.did })
	reload(a.did, TEXT, companion(M0))
	check(#Designs.sql.query(("SELECT seq FROM " .. SavedNames.MOTION_STEPS_TABLE .. " WHERE did = ?"), { a.did }) == n, "a reload with no step leaves no note")
	Project.forget(a.did)
	check(#Designs.sql.query(("SELECT seq FROM " .. SavedNames.MOTION_STEPS_TABLE .. " WHERE did = ?"), { a.did }) == 0, "forgetting the design removes its notes")
end

check(#ran == 0, `no imported code ran (calls: {table.concat(ran, ",")})`)
for _, n in notes do
	print("note " .. n)
end
print(`a150 reload: {passed} passed, {failed} failed`)
