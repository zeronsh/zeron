--!nonstrict
-- Keyframe animation for the board (wired in by design-lab/timeline_patch.py).
--
-- A Design's motion is a small document of its own, kept beside the Design
-- in the plugin's SQLite database (table `design_timeline`, one row per
-- Design: `did`, `data` (JSON, schema below), `updated` (os.time)). It is
-- not part of the Design: playing, scrubbing and editing keys never write the
-- Design and never add undo steps. Agents and the service can read and write
-- the same row.
--
-- Schema (v = 1):
--   {
--     "v": 1,
--     "duration": 1200,          -- ms, 100..60000
--     "loop": true,
--     "ease": "out",             -- default ease of new keys
--     "tracks": {
--       "<layer id>": {          -- a node id of the Design
--         "x":       [ { "t": 0, "v": -40, "ease": "out" }, { "t": 600, "v": 0 } ],
--         "y":       [ ... ],     -- board units, added to the layer's place
--         "opacity": [ ... ],     -- 0..1, times the layer's own opacity
--         "rotate":  [ ... ],     -- degrees, clockwise, about the layer's centre
--         "scale":   [ ... ]      -- factor, about the layer's centre
--       }
--     }
--   }
-- A key's `t` is ms from the start (0..duration), its `ease` shapes the way
-- from it to the next key: "linear", "ease", "in", "out", "inOut", "back",
-- "step" (hold), or [x1, y1, x2, y2] (a CSS cubic-bezier). A property with
-- no keys rests (x, y, rotate 0; opacity, scale 1). Before the first key a
-- property holds the first key's value, after the last the last's.
--
-- Playback runs on `ui.now()` (monotonic ms): position = elapsed since play,
-- wrapped by the duration when looping. Ticks fall on a grid of FRAME_MS
-- (120 Hz) anchored at the run's start, so steps stay even. Each layer's
-- pose is computed once per frame and shared by every board and draw. Each
-- tick only the board items whose
-- roots hold an animated layer whose pose changed draw again (the same
-- per-item key bump tab/motion.luau uses); the pose is handed to
-- tab/draw.luau as a live map and opacity, so nothing of the Design changes.
-- Closing the timeline redraws those roots at rest.
--
-- The top level touches no `ui`, service or other module (tests run it in
-- plain Luau through `M.use`).

local M = {}

M.TABLE = "design_timeline"
M.PROPS = { "x", "y", "opacity", "rotate", "scale" }
M.REST = { x = 0, y = 0, opacity = 1, rotate = 0, scale = 1 }
M.LABEL = { x = "X", y = "Y", opacity = "Opacity", rotate = "Rotate", scale = "Scale" }
M.EASES = { "linear", "ease", "in", "out", "inOut", "back", "step" }
M.BEZIER = {
	ease = { 0.25, 0.1, 0.25, 1 },
	["in"] = { 0.42, 0, 1, 1 },
	out = { 0, 0, 0.58, 1 },
	inOut = { 0.42, 0, 0.58, 1 },
	back = { 0.34, 1.56, 0.64, 1 },
}
M.TICK_MS = 16
-- Playback ticks on a grid of this period anchored at the run's start, so
-- frames land evenly (up to a 120 Hz display) instead of drifting by the
-- tick's own cost each time.
M.FRAME_MS = 1000 / 120
M.SAVE_MS = 400
M.CLOSE_GRACE_MS = 1500
M.MIN_DURATION, M.MAX_DURATION = 100, 60000

-- ── environment ───────────────────────────────────────────────────────────

local env: any = {}
local function U(): any
	return env.ui or ui
end
local zeron_lib = nil
local function db(): any
	if env.db then
		return env.db
	end
	if not zeron_lib then
		zeron_lib = require("../zeron")("design-lab")
	end
	return zeron_lib.db
end
local function service(): any
	if env.service then
		return env.service()
	end
	if not zeron_lib then
		zeron_lib = require("../zeron")("design-lab")
	end
	return zeron_lib.service()
end
local Draw_mod = nil
local function Draw(): any
	if env.draw then
		return env.draw
	end
	if not Draw_mod then
		Draw_mod = require("./draw")
	end
	return Draw_mod
end

-- ── JSON (the tab has no codec) ───────────────────────────────────────────

local function is_array(t: any): boolean
	if next(t) == nil then
		return false
	end
	local n = 0
	for k in t do
		if type(k) ~= "number" then
			return false
		end
		n += 1
	end
	return n == #t
end

local ESC = { ['"'] = '\\"', ["\\"] = "\\\\", ["\n"] = "\\n", ["\r"] = "\\r", ["\t"] = "\\t" }
local function enc(v: any, out: { string })
	local t = type(v)
	if t == "table" then
		if is_array(v) then
			table.insert(out, "[")
			for i, x in v do
				if i > 1 then
					table.insert(out, ",")
				end
				enc(x, out)
			end
			table.insert(out, "]")
		else
			local keys = {}
			for k in v do
				table.insert(keys, tostring(k))
			end
			table.sort(keys)
			table.insert(out, "{")
			for i, k in keys do
				if i > 1 then
					table.insert(out, ",")
				end
				enc(k, out)
				table.insert(out, ":")
				enc(v[k] == nil and v[tonumber(k)] or v[k], out)
			end
			table.insert(out, "}")
		end
	elseif t == "string" then
		table.insert(out, '"' .. string.gsub(v, '[%c"\\]', function(c)
			return ESC[c] or string.format("\\u%04x", string.byte(c))
		end) .. '"')
	elseif t == "number" then
		if v ~= v or v == math.huge or v == -math.huge then
			table.insert(out, "0")
		elseif v == math.floor(v) and math.abs(v) < 1e15 then
			table.insert(out, string.format("%d", v))
		else
			table.insert(out, string.format("%.6g", v))
		end
	elseif t == "boolean" then
		table.insert(out, tostring(v))
	else
		table.insert(out, "null")
	end
end

function M.encode(v: any): string
	local out = {}
	enc(v, out)
	return table.concat(out)
end

function M.decode(s: string): any
	local i = 1
	local function ws()
		i = string.find(s, "[^ \t\r\n]", i) or (#s + 1)
	end
	local value
	local function str(): string
		local parts = {}
		i += 1
		while true do
			local c = string.sub(s, i, i)
			if c == "" then
				error("json: open string")
			elseif c == '"' then
				i += 1
				return table.concat(parts)
			elseif c == "\\" then
				local e = string.sub(s, i + 1, i + 1)
				if e == "u" then
					local code = tonumber(string.sub(s, i + 2, i + 5), 16) or 63
					table.insert(parts, utf8.char(code))
					i += 6
				else
					table.insert(parts, ({ n = "\n", r = "\r", t = "\t", b = "\b", f = "\f" })[e] or e)
					i += 2
				end
			else
				local j = string.find(s, '["\\]', i) or (#s + 1)
				table.insert(parts, string.sub(s, i, j - 1))
				i = j
			end
		end
	end
	function value(): any
		ws()
		local c = string.sub(s, i, i)
		if c == "{" then
			local t = {}
			i += 1
			ws()
			if string.sub(s, i, i) == "}" then
				i += 1
				return t
			end
			while true do
				ws()
				if string.sub(s, i, i) ~= '"' then
					error("json: key expected")
				end
				local k = str()
				ws()
				if string.sub(s, i, i) ~= ":" then
					error("json: colon expected")
				end
				i += 1
				t[k] = value()
				ws()
				local d = string.sub(s, i, i)
				i += 1
				if d == "}" then
					return t
				elseif d ~= "," then
					error("json: comma expected")
				end
			end
		elseif c == "[" then
			local t = {}
			i += 1
			ws()
			if string.sub(s, i, i) == "]" then
				i += 1
				return t
			end
			while true do
				table.insert(t, value())
				ws()
				local d = string.sub(s, i, i)
				i += 1
				if d == "]" then
					return t
				elseif d ~= "," then
					error("json: comma expected")
				end
			end
		elseif c == '"' then
			return str()
		elseif string.sub(s, i, i + 3) == "true" then
			i += 4
			return true
		elseif string.sub(s, i, i + 4) == "false" then
			i += 5
			return false
		elseif string.sub(s, i, i + 3) == "null" then
			i += 4
			return nil
		else
			local num = string.match(s, "^-?%d+%.?%d*[eE]?[-+]?%d*", i)
			if not num or num == "" then
				error("json: bad value at " .. i)
			end
			i += #num
			return tonumber(num)
		end
	end
	local v = value()
	ws()
	if i <= #s then
		error("json: trailing text")
	end
	return v
end

-- ── easing ────────────────────────────────────────────────────────────────

local function bezier(p: { number }, x: number): number
	local x1, y1, x2, y2 = p[1], p[2], p[3], p[4]
	-- (polynomial coefficients: B(u) = ((a u + b) u + c) u)
	local cx = 3 * x1
	local bxc = 3 * (x2 - x1) - cx
	local ax = 1 - cx - bxc
	local cy = 3 * y1
	local byc = 3 * (y2 - y1) - cy
	local ay = 1 - cy - byc
	-- Newton first (a few steps converge for every sane curve), bisection
	-- as the fallback when the slope flattens.
	local u = x
	for _ = 1, 6 do
		local err = ((ax * u + bxc) * u + cx) * u - x
		if math.abs(err) < 1e-6 then
			return ((ay * u + byc) * u + cy) * u
		end
		local slope = (3 * ax * u + 2 * bxc) * u + cx
		if math.abs(slope) < 1e-6 then
			break
		end
		u -= err / slope
		if u < 0 or u > 1 then
			break
		end
	end
	local lo, hi = 0, 1
	u = x
	for _ = 1, 30 do
		local v = ((ax * u + bxc) * u + cx) * u
		if math.abs(v - x) < 1e-6 then
			break
		end
		if v < x then
			lo = u
		else
			hi = u
		end
		u = (lo + hi) / 2
	end
	return ((ay * u + byc) * u + cy) * u
end

-- (a custom curve's clamped points, once per ease table; edits replace the
-- table, see valid_ease)
local custom_curves = setmetatable({}, { __mode = "k" })

-- The eased fraction of the way at `u` (0..1).
function M.ease(e: any, u: number): number
	u = math.clamp(u, 0, 1)
	if e == "step" then
		return if u >= 1 then 1 else 0
	elseif e == "linear" or e == nil then
		return u
	elseif type(e) == "table" and #e == 4 then
		local p = custom_curves[e]
		if not p then
			p = { tonumber(e[1]) or 0, tonumber(e[2]) or 0, tonumber(e[3]) or 1, tonumber(e[4]) or 1 }
			p[1], p[3] = math.clamp(p[1], 0, 1), math.clamp(p[3], 0, 1)
			custom_curves[e] = p
		end
		return bezier(p, u)
	end
	local p = M.BEZIER[e]
	return if p then bezier(p, u) else u
end

-- ── the document ──────────────────────────────────────────────────────────

function M.blank(): any
	return { v = 1, duration = 1200, loop = true, ease = "out", tracks = {} }
end

local function valid_ease(e: any): any
	if type(e) == "string" and (e == "linear" or e == "step" or M.BEZIER[e]) then
		return e
	elseif type(e) == "table" and #e == 4 then
		for k = 1, 4 do
			if type(e[k]) ~= "number" then
				return nil
			end
		end
		return { e[1], e[2], e[3], e[4] }
	end
	return nil
end

local function sort_keys(keys: { any })
	table.sort(keys, function(a, b)
		return a.t < b.t
	end)
end

-- A document read from storage or an agent, made safe to play: unknown
-- fields dropped, numbers clamped, keys sorted, one key per time.
function M.normalize(d: any): any
	local out = M.blank()
	if type(d) ~= "table" then
		return out
	end
	out.duration = math.clamp(math.floor(tonumber(d.duration) or out.duration), M.MIN_DURATION, M.MAX_DURATION)
	if d.loop ~= nil then
		out.loop = d.loop == true
	end
	out.ease = valid_ease(d.ease) or out.ease
	for id, tr in (type(d.tracks) == "table" and d.tracks) or {} do
		if type(id) == "string" and type(tr) == "table" then
			local track = {}
			for _, p in M.PROPS do
				local keys = {}
				local seen = {}
				for _, k in (type(tr[p]) == "table" and tr[p]) or {} do
					local t, v = tonumber(type(k) == "table" and k.t), tonumber(type(k) == "table" and k.v)
					if t and v and v == v then
						t = math.clamp(math.floor(t + 0.5), 0, out.duration)
						if p == "opacity" then
							v = math.clamp(v, 0, 1)
						end
						local key = { t = t, v = v, ease = valid_ease(k.ease) }
						if seen[t] then
							keys[seen[t]] = key
						else
							table.insert(keys, key)
							seen[t] = #keys
						end
					end
				end
				if #keys > 0 then
					sort_keys(keys)
					track[p] = keys
				end
			end
			if next(track) then
				out.tracks[id] = track
			end
		end
	end
	return out
end

-- A property's value at `t` (ms); nil when it has no keys.
function M.value(keys: { any }?, t: number, default_ease: any?): number?
	if not keys or #keys == 0 then
		return nil
	end
	if t <= keys[1].t then
		return keys[1].v
	end
	local n = #keys
	if t >= keys[n].t then
		return keys[n].v
	end
	local lo, hi = 1, n
	while hi - lo > 1 do
		local mid = (lo + hi) // 2
		if keys[mid].t <= t then
			lo = mid
		else
			hi = mid
		end
	end
	local a, b = keys[lo], keys[hi]
	local span = b.t - a.t
	if span <= 0 then
		return b.v
	end
	local e = M.ease(a.ease or default_ease or "linear", (t - a.t) / span)
	return a.v + (b.v - a.v) * e
end

-- A layer's pose at `t`: { x, y, opacity, rotate, scale }, or nil without a track.
function M.pose(d: any, id: string, t: number): any
	local tr = d and d.tracks[id]
	if not tr then
		return nil
	end
	local p = {}
	for _, name in M.PROPS do
		local v = M.value(tr[name], t, d.ease)
		p[name] = if v == nil then M.REST[name] else v
	end
	return p
end

function M.is_rest(p: any): boolean
	return math.abs(p.x) < 1e-6 and math.abs(p.y) < 1e-6 and math.abs(p.rotate) < 1e-6
		and math.abs(p.opacity - 1) < 1e-6 and math.abs(p.scale - 1) < 1e-6
end

local function key_index(keys: { any }?, t: number): number?
	for i, k in keys or {} do
		if math.abs(k.t - t) < 0.5 then
			return i
		end
	end
	return nil
end

function M.key_at(d: any, id: string, prop: string, t: number): any
	local tr = d.tracks[id]
	local keys = tr and tr[prop]
	local i = key_index(keys, t)
	return if i then keys[i] else nil
end

-- Adds or replaces the key of `prop` at `t`.
function M.set_key(d: any, id: string, prop: string, t: number, v: number, ease: any?)
	assert(M.REST[prop] ~= nil, "unknown property " .. tostring(prop))
	t = math.clamp(math.floor(t + 0.5), 0, d.duration)
	if prop == "opacity" then
		v = math.clamp(v, 0, 1)
	end
	local tr = d.tracks[id]
	if not tr then
		tr = {}
		d.tracks[id] = tr
	end
	local keys = tr[prop]
	if not keys then
		keys = {}
		tr[prop] = keys
	end
	local i = key_index(keys, t)
	if i then
		keys[i].v = v
		if ease ~= nil then
			keys[i].ease = valid_ease(ease)
		end
	else
		table.insert(keys, { t = t, v = v, ease = valid_ease(ease) or d.ease })
		sort_keys(keys)
	end
end

-- Removes the key of `prop` at `t`; the track goes when empty.
function M.remove_key(d: any, id: string, prop: string, t: number): boolean
	local tr = d.tracks[id]
	local keys = tr and tr[prop]
	local i = key_index(keys, t)
	if not i then
		return false
	end
	table.remove(keys, i)
	if #keys == 0 then
		tr[prop] = nil
	end
	if next(tr) == nil then
		d.tracks[id] = nil
	end
	return true
end

-- Sets the ease of every key of `id` at `t`.
function M.set_ease(d: any, id: string, t: number, ease: any): number
	local n = 0
	for _, keys in d.tracks[id] or {} do
		local i = key_index(keys, t)
		if i then
			keys[i].ease = valid_ease(ease)
			n += 1
		end
	end
	return n
end

-- Every key time of a layer (or of all layers), sorted, once each.
function M.times(d: any, id: string?): { number }
	local seen, out = {}, {}
	for tid, tr in d.tracks do
		if id == nil or tid == id then
			for _, keys in tr do
				for _, k in keys do
					if not seen[k.t] then
						seen[k.t] = true
						table.insert(out, k.t)
					end
				end
			end
		end
	end
	table.sort(out)
	return out
end

-- Changes the duration, scaling key times when `scale` (else clamping).
function M.set_duration(d: any, ms: number, scale: boolean?)
	ms = math.clamp(math.floor(ms + 0.5), M.MIN_DURATION, M.MAX_DURATION)
	local f = ms / d.duration
	d.duration = ms
	for _, tr in d.tracks do
		for p, keys in tr do
			for _, k in keys do
				k.t = math.clamp(math.floor((if scale then k.t * f else k.t) + 0.5), 0, ms)
			end
			-- (two keys clamped onto one time: the later wins)
			local by = {}
			for _, k in keys do
				by[k.t] = k
			end
			local list = {}
			for _, k in by do
				table.insert(list, k)
			end
			sort_keys(list)
			tr[p] = list
		end
	end
end

-- Presets on a layer, from `at` (ms); the duration grows to fit.
M.PRESETS = {
	{ id = "fade_up", label = "Fade up" },
	{ id = "pop", label = "Pop" },
	{ id = "slide_left", label = "Slide in" },
	{ id = "spin", label = "Spin" },
}
function M.preset(d: any, id: string, name: string, at: number?)
	local t0 = math.max(0, math.floor(at or 0))
	local len = 600
	if t0 + len > d.duration then
		d.duration = math.min(M.MAX_DURATION, t0 + len)
	end
	local t1 = math.min(d.duration, t0 + len)
	local function two(prop, a, b, ease)
		M.remove_key(d, id, prop, t0)
		M.remove_key(d, id, prop, t1)
		M.set_key(d, id, prop, t0, a, ease)
		M.set_key(d, id, prop, t1, b, ease)
	end
	if name == "fade_up" then
		two("opacity", 0, 1, "out")
		two("y", 24, 0, "out")
	elseif name == "pop" then
		two("opacity", 0, 1, "out")
		two("scale", 0.6, 1, "back")
	elseif name == "slide_left" then
		two("opacity", 0, 1, "out")
		two("x", -60, 0, "out")
	elseif name == "spin" then
		two("rotate", -90, 0, "back")
		two("scale", 0.8, 1, "out")
		two("opacity", 0, 1, "out")
	else
		error("unknown preset " .. tostring(name))
	end
end

-- ── the pose on the board ─────────────────────────────────────────────────

-- A root's nodes by id, once per root table (a root changes by being replaced).
local node_ix = setmetatable({}, { __mode = "k" })
local function nodes_of(root: any): any
	local got = node_ix[root]
	if not got then
		got = {}
		for _, it in (type(root) == "table" and root.nodes) or {} do
			if it.id ~= nil then
				got[it.id] = it
			end
		end
		node_ix[root] = got
	end
	return got
end

-- Board-space map of a pose about the node's centre.
function M.pose_map(it: any, p: any): any
	local D = Draw()
	local box = it.box or { x = 0, y = 0, w = 0, h = 0 }
	local cx, cy = D.apply(D.local_map(it), (box.w or 0) / 2, (box.h or 0) / 2)
	local s = p.scale
	local m = { a = s, b = 0, c = 0, d = s, e = cx - s * cx, f = cy - s * cy }
	if math.abs(p.rotate) > 1e-9 then
		-- (draw's rotation turns counter-clockwise in the file's sense)
		m = D.compose(D.rotation(-p.rotate, cx, cy), m)
	end
	return D.compose(D.translate(p.x, p.y), m)
end

-- ── the session (what plays, where) ───────────────────────────────────────

local S = {
	did = nil, -- the Design whose timeline is open
	doc = nil,
	active = false, -- open: poses show on the board
	playing = false,
	pos = 0, -- ms
	t0 = 0, -- ui.now() at position 0 of this run
	gen = 0,
	rev = 0,
	ticks = 0,
	bumps = 0,
	saves = 0,
	dirty = false,
	save_gen = 0,
	epoch = 0, -- bumped whenever the open doc (or which doc is open) changes
}
M.session = S
local docs = {} -- did → doc (loaded once)
local loading = {} -- did → { callbacks }
local canvases = {} -- { roots, did, sigs = { [root id]: sig } }
local states = {} -- name → ui state (UI follows these)
local warned = {}

local function warn(k: string, msg: string)
	if not warned[k] then
		warned[k] = true
		print("design-lab: timeline: " .. msg)
	end
end

local function st(name: string, default: any): any
	local s = states[name]
	if not s then
		s = U().state("design-lab.timeline." .. name, default)
		states[name] = s
	end
	return s
end
-- ZGX prefixes named state with the calling module. Share the actual
-- signals so a compositor in another file observes the panel's clock.
function M.signals()
    return st("active",false), st("rev",0), st("pos",0)
end
-- (what the UI was last told: a tick sets only what changed)
local shown = { pos = nil :: number?, playing = nil :: boolean? }
local function publish()
	local ok, err = pcall(function()
		if shown.pos ~= S.pos then
			shown.pos = S.pos
			st("pos", 0):set(S.pos)
		end
		if shown.playing ~= S.playing then
			shown.playing = S.playing
			st("playing", false):set(S.playing)
		end
	end)
	if not ok then
		shown.pos, shown.playing = nil, nil
		warn("state", tostring(err))
	end
end
local function publish_rev()
	S.rev += 1
	pcall(function()
		st("rev", 0):set(S.rev)
		st("active", false):set(if S.active then S.did else false)
	end)
end

-- The doc changed (an edit, a reload, another doc open): cached poses go.
local function invalidate()
	S.epoch += 1
end

-- Each layer's pose at the playhead, computed once per frame and shared by
-- every root, board and draw of that frame (nil entries: at rest).
local frame = { epoch = -1, pos = -1, doc = nil :: any, poses = {} :: any }
local function pose_now(id: string): any
	local doc = S.doc
	if frame.epoch ~= S.epoch or frame.pos ~= S.pos or frame.doc ~= doc then
		frame.epoch, frame.pos, frame.doc = S.epoch, S.pos, doc
		frame.poses = {}
	end
	local got = frame.poses[id]
	if got == nil then
		local p = M.pose(doc, id, S.pos)
		got = if p and not M.is_rest(p) then p else false
		frame.poses[id] = got
	end
	return got or nil
end

-- A root's animated nodes ({ id, it } pairs), once per root table and doc.
local animated_ix = setmetatable({}, { __mode = "k" })
local function animated_of(root: any): { any }
	local got = animated_ix[root]
	if got and got.epoch == S.epoch and got.doc == S.doc then
		return got.list
	end
	local list = {}
	local ix = nodes_of(root)
	for id in S.doc.tracks do
		local it = ix[id]
		if it then
			table.insert(list, { id = id, it = it })
		end
	end
	animated_ix[root] = { epoch = S.epoch, doc = S.doc, list = list }
	return list
end

-- The pose of every animated node of `root` now; nil when the timeline is
-- closed or none of its nodes moves. One table per root and frame.
local root_poses = setmetatable({}, { __mode = "k" })
local function poses_for(root: any, did: string?): any
	if not S.active or not S.doc or (did ~= nil and did ~= S.did) then
		return nil
	end
	local c = root_poses[root]
	if c and c.epoch == S.epoch and c.pos == S.pos and c.doc == S.doc then
		return c.out
	end
	local out = nil
	for _, a in animated_of(root) do
		local p = pose_now(a.id)
		if p then
			out = out or {}
			out[a.id] = { it = a.it, p = p }
		end
	end
	root_poses[root] = { epoch = S.epoch, pos = S.pos, doc = S.doc, out = out }
	return out
end

-- Whether two frames' poses of a root look the same (to the precision a
-- board shows: 1/1000 unit, 1/10000 of opacity and scale).
local function close_to(a: number, b: number, tol: number): boolean
	return math.abs(a - b) < tol
end
local function same_poses(a: any, b: any): boolean
	if a == b then
		return true
	end
	if not a or not b then
		return false
	end
	for id, e in a do
		local f = b[id]
		if not f then
			return false
		end
		local p, q = e.p, f.p
		if p ~= q and not (close_to(p.x, q.x, 5e-4) and close_to(p.y, q.y, 5e-4) and close_to(p.rotate, q.rotate, 5e-4)
			and close_to(p.opacity, q.opacity, 5e-5) and close_to(p.scale, q.scale, 5e-5)) then
			return false
		end
	end
	for id in b do
		if not a[id] then
			return false
		end
	end
	return true
end

-- The live state draw_root takes: `base` (a drag's, or false) with the poses
-- of this root's animated nodes added.
function M.live_for(root: any, base: any, did: string?): any
	local poses = poses_for(root, did)
	if not poses then
		return base
	end
	local live = {}
	if type(base) == "table" and not (base.v ~= nil and base.v ~= root.v) then
		live = table.clone(base)
	end
	local maps = if live.maps then table.clone(live.maps) else {}
	local ops = if live.ops then table.clone(live.ops) else {}
	local any_map = false
	for id, e in poses do
		local p = e.p
		if math.abs(p.x) > 1e-9 or math.abs(p.y) > 1e-9 or math.abs(p.rotate) > 1e-9 or math.abs(p.scale - 1) > 1e-9 then
			-- (the entry lives for this frame only: its map is reused by
			-- every draw of the root until the playhead moves)
			local m = e.m
			if not m then
				m = M.pose_map(e.it, p)
				e.m = m
			end
			maps[id] = if maps[id] then Draw().compose(m, maps[id]) else m
			any_map = true
		end
		if math.abs(p.opacity - 1) > 1e-9 then
			ops[id] = (ops[id] or 1) * p.opacity
		end
	end
	live.maps = if any_map or next(maps) then maps else nil
	live.ops = if next(ops) then ops else nil
	return live
end

-- A board's draw_item for Design `did`: draw_root with the pose added.
local drawers = {}
function M.drawer(did: string?): (c: any, root: any, live: any) -> ()
	local k = did or "\0"
	local f = drawers[k]
	if not f then
		f = function(c: any, root: any, live: any)
			Draw().draw_root(c, root, M.live_for(root, live, did))
		end
		drawers[k] = f
	end
	return f
end
-- (without a Design id: whatever is open)
function M.draw_root(c: any, root: any, live: any)
	M.drawer(nil)(c, root, live)
end

-- The board items whose pose changed draw again (or all with poses, `force`).
local function refresh(force: boolean?)
	local Ui = U()
	local function run()
		for _, cv in canvases do
            -- The compositor follows the playhead directly for retained tracks.
            if cv.gpu and cv.gpu.retained then
                table.clear(cv.sigs)
                continue
            end
			local mine = cv.did == nil or cv.did == S.did
			if not mine and next(cv.sigs) == nil then
				-- (another Design's board, nothing posed on it: no work)
				continue
			end
			local list = cv.roots:peek() or {}
			local items = cv.roots.items
			for i, r in list do
				local poses = if mine then poses_for(r, cv.did) else nil
				local was = cv.sigs[r.id]
				if not same_poses(poses, was) or (force and poses ~= nil) then
					cv.sigs[r.id] = poses
					S.bumps += 1
					local ok, why = pcall(function()
						items:set_key({ i, "timeline" }, S.bumps)
					end)
					if not ok then
						warn("bump", tostring(why))
					end
				end
			end
		end
	end
	if Ui.batch then
		Ui.batch(run)
	else
		run()
	end
end
-- (callers may have changed the doc in place: poses are computed afresh)
M.refresh = function(force: boolean?)
	invalidate()
	refresh(force)
end

-- ── playback ──────────────────────────────────────────────────────────────

local function stop_loop()
	S.gen += 1
end

local tick: () -> ()
-- The wait until the next frame of the grid anchored at S.t0: ticks land on
-- whole frames of the run whatever a tick (or a slow timer) cost, so poses
-- advance by even steps. Never less than a millisecond (a late timer waits
-- for the following frame instead of firing twice).
function M.next_delay(now: number, t0: number, period: number?): number
	local f = period or M.FRAME_MS
	local e = math.max(0, now - t0)
	local wait = f - (e % f)
	if wait < 1 then
		wait += f
	end
	return wait
end
local function schedule()
	local g = S.gen
	local Ui = U()
	local function advance()
		if g == S.gen and S.playing then
			tick()
		end
	end
	if Ui.next_frame and Ui.next_frame(advance) then return end
	Ui.after(M.next_delay(Ui.now(), S.t0), advance)
end

-- Position at `now` of the run that started at S.t0.
local function position_at(now: number): (number, boolean)
	local d = S.doc and S.doc.duration or 1
	local e = math.max(0, now - S.t0)
	if S.doc and S.doc.loop then
		return e % d, false
	end
	if e >= d then
		return d, true
	end
	return e, false
end

function tick()
	S.ticks += 1
	local pos, ended = position_at(U().now())
	S.pos = pos
	if ended then
		S.playing = false
		stop_loop()
	end
	refresh()
	publish()
	if S.playing then
		schedule()
	end
end

function M.play()
	if not S.active or not S.doc or S.playing then
		return
	end
	local d = S.doc.duration
	if not S.doc.loop and S.pos >= d then
		S.pos = 0
		refresh()
	end
	S.playing = true
	S.t0 = U().now() - S.pos
	stop_loop()
	publish()
	schedule()
end

-- After the doc changed under a running playhead (a new duration, loop
-- switched, a reload): keep the place, clamp it, and re-anchor the clock so
-- the next tick continues from it instead of jumping.
local function rebase()
	if not S.doc then
		return
	end
	-- (the last tick's place: the clock's elapsed time means another place
	-- under a new duration)
	S.pos = math.clamp(S.pos, 0, S.doc.duration)
	if S.playing then
		S.t0 = U().now() - S.pos
	end
end

function M.pause()
	if not S.playing then
		return
	end
	S.pos = position_at(U().now())
	S.playing = false
	stop_loop()
	refresh()
	publish()
end

function M.toggle_play()
	if S.playing then
		M.pause()
	else
		M.play()
	end
end

function M.seek(ms: number)
	if not S.doc then
		return
	end
	S.pos = math.clamp(ms, 0, S.doc.duration)
	if S.playing then
		S.t0 = U().now() - S.pos
	end
	refresh()
	publish()
end

function M.rewind()
	M.seek(0)
end

-- ── storage (zeron.db) ────────────────────────────────────────────────────

local table_made = false
local function with_table(then_: () -> ())
	if table_made then
		then_()
		return
	end
	db().exec(`CREATE TABLE IF NOT EXISTS {M.TABLE} (did TEXT PRIMARY KEY, data TEXT NOT NULL, updated INTEGER NOT NULL)`)
		:after(function()
			table_made = true
			then_()
		end, function(e)
			warn("table", tostring(e))
		end)
end

-- Loads Design `did`'s timeline (cached after the first read); `done(doc)`.
function M.load(did: string, done: ((any) -> ())?)
	if docs[did] then
		if done then
			done(docs[did])
		end
		return
	end
	if loading[did] then
		if done then
			table.insert(loading[did], done)
		end
		return
	end
	local waiting = if done then { done } else {}
	loading[did] = waiting
	local function finish(doc: any)
		docs[did] = docs[did] or doc
		loading[did] = nil
		for _, f in waiting do
			f(docs[did])
		end
	end
	with_table(function()
		db().query(`SELECT data FROM {M.TABLE} WHERE did = ?`, { did }):after(function(rows)
			local row = type(rows) == "table" and rows[1]
			local doc = M.blank()
			if row and type(row.data) == "string" then
				local ok, parsed = pcall(M.decode, row.data)
				if ok then
					doc = M.normalize(parsed)
				else
					warn("parse:" .. did, tostring(parsed))
				end
			end
			finish(doc)
		end, function(e)
			warn("load", tostring(e))
			finish(M.blank())
		end)
	end)
end

-- Writes Design `did`'s timeline now.
function M.save_now(did: string, done: (() -> ())?)
	local doc = docs[did]
	if not doc then
		return
	end
	local text = M.encode(doc)
	with_table(function()
		-- (an upsert: columns the service adds, a revision, are kept)
		db().exec(`INSERT INTO {M.TABLE} (did, data, updated) VALUES (?, ?, ?) ON CONFLICT(did) DO UPDATE SET data = excluded.data, updated = excluded.updated`, { did, text, os.time() })
			:after(function()
				S.saves += 1
				if done then
					done()
				end
			end, function(e)
				warn("save", tostring(e))
			end)
	end)
end

-- An edit: redraw, then save once edits settle (never per tick).
local function edited()
	invalidate()
	rebase()
	S.dirty = true
	S.save_gen += 1
	local g, did = S.save_gen, S.did
	U().after(M.SAVE_MS, function()
		if g == S.save_gen and did then
			S.dirty = false
			M.save_now(did)
		end
	end)
	refresh()
	publish_rev()
	publish()
end

-- Applies `fn(doc)` to the open timeline as one edit.
function M.edit(fn: (any) -> ())
	if not S.doc then
		return
	end
	fn(S.doc)
	edited()
end

-- Replaces Design `did`'s timeline (an agent's, a test's): normalized, saved.
function M.replace(did: string, data: any)
	docs[did] = M.normalize(data)
	if S.did == did then
		S.doc = docs[did]
		edited()
	else
		M.save_now(did)
	end
end

-- A timeline written elsewhere (the service's `timeline` event after an
-- agent's design_timeline: { did, data = JSON text or table }; the row is
-- already stored). The open timeline shows it at once, a closed one's cache
-- takes it; unsaved edits on the open timeline win (they are saved over it).
-- Returns what happened: "open", "cached", "dirty", "ignored" or "bad".
function M.external(e: any): string
	if type(e) ~= "table" or type(e.did) ~= "string" then
		return "ignored"
	end
	local did, data = e.did, e.data
	if type(data) == "string" then
		local ok, parsed = pcall(M.decode, data)
		if not ok then
			warn("event:" .. did, tostring(parsed))
			return "bad"
		end
		data = parsed
	end
	if type(data) ~= "table" then
		return "bad"
	end
	if S.active and S.did == did and S.dirty then
		return "dirty"
	end
	local doc = M.normalize(data)
	if S.active and S.did == did then
		docs[did] = doc
		if S.doc then
			S.doc = doc
			invalidate()
			rebase()
			refresh()
			publish_rev()
			publish()
		end
		return "open"
	end
	if docs[did] or loading[did] then
		-- (a load in flight finishes with this one: `finish` keeps docs[did])
		docs[did] = doc
		return "cached"
	end
	return "ignored"
end

local listening = false
local function listen()
	if listening then
		return
	end
	local ok, err = pcall(function()
		service():on("timeline", function(e: any)
			M.external(e)
		end)
	end)
	if ok then
		listening = true
	else
		warn("listen", tostring(err))
	end
end

-- ── opening and closing ───────────────────────────────────────────────────

function M.open(did: string, done: (() -> ())?)
	listen()
	if S.active and S.did == did then
		if done then
			done()
		end
		return
	end
	if S.active then
		M.close()
	end
	S.did = did
	S.active = true
	S.pos, S.playing = 0, false
	publish_rev()
	M.load(did, function(doc)
		if S.did ~= did or not S.active then
			return
		end
		S.doc = doc
		refresh()
		publish_rev()
		publish()
		if done then
			done()
		end
	end)
end

-- Closes the timeline: the board shows the Design at rest again.
function M.close()
	if not S.active then
		return
	end
	if S.dirty and S.did then
		S.save_gen += 1
		S.dirty = false
		M.save_now(S.did)
	end
	S.playing = false
	stop_loop()
	S.active = false
	refresh()
	S.doc = nil
	S.pos = 0
	publish_rev()
	publish()
end

function M.is_open(did: string?): boolean
	return S.active and (did == nil or S.did == did)
end

-- A board shows `cv.roots` (tab/roots.luau) of Design `cv.did`. Returns its cleanup.
function M.attach(cv: any): () -> ()
	local entry = { roots = cv.roots, did = cv.did, gpu = cv.gpu, sigs = {} }
	table.insert(canvases, entry)
	if S.active then
		refresh()
	end
	return function()
		local i = table.find(canvases, entry)
		if i then
			table.remove(canvases, i)
		end
		-- (the Design's last board gone, and not back soon (a remount): close)
		local did = entry.did
		if S.active and (did == nil or did == S.did) then
			U().after(M.CLOSE_GRACE_MS, function()
				if not S.active or (did ~= nil and did ~= S.did) then
					return
				end
				for _, cv in canvases do
					if cv.did == nil or cv.did == S.did then
						return
					end
				end
				M.close()
			end)
		end
	end
end

-- Tests and status.
function M.stats(): any
	return {
		active = S.active, playing = S.playing, pos = S.pos, ticks = S.ticks, bumps = S.bumps,
		saves = S.saves, canvases = #canvases, did = S.did,
	}
end
function M.use(e: any)
	env = e or {}
	table.clear(states)
	shown.pos, shown.playing = nil, nil
	table_made = false
	listening = false
end
function M.reset()
	stop_loop()
	S.did, S.doc, S.active, S.playing, S.pos, S.t0 = nil, nil, false, false, 0, 0
	S.ticks, S.bumps, S.saves, S.rev, S.dirty = 0, 0, 0, 0, false
	S.save_gen += 1
	table.clear(docs)
	table.clear(loading)
	table.clear(canvases)
	table.clear(states)
	table.clear(warned)
	shown.pos, shown.playing = nil, nil
	invalidate()
	table_made = false
	listening = false
end

-- ── UI ────────────────────────────────────────────────────────────────────

local W = 600 -- the panel
local LABEL_W, FIELD_W, KEY_W, GAP = 58, 64, 22, 6
local LANE_W = W - 24 - LABEL_W - FIELD_W - KEY_W - 3 * GAP
M.PANEL_W = W

local ICON = {
	timeline = '<path d="M3 7h18M3 17h18"/><path d="M7 4.5l2.5 2.5L7 9.5 4.5 7z"/><path d="M15 14.5l2.5 2.5-2.5 2.5-2.5-2.5z"/>',
	play = '<path d="M8 5.5v13l10-6.5z"/>',
	pause = '<path d="M9 6v12M15 6v12"/>',
	rewind = '<path d="M6 6v12"/><path d="M18 6.5v11L9.5 12z"/>',
	close = '<path d="M7 7l10 10M17 7L7 17"/>',
	diamond = '<path d="M12 5l7 7-7 7-7-7z"/>',
	loop = '<path d="M17 2.5l3 3-3 3"/><path d="M4 11.5v-1a5 5 0 0 1 5-5h11"/><path d="M7 21.5l-3-3 3-3"/><path d="M20 12.5v1a5 5 0 0 1-5 5H4"/>',
}

local function svg(Ui: any, body: string, size: number, fill: boolean?): any
	return Ui.svg {
		code = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="{if fill then "#000000" else "none"}" stroke="#000000" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">{body}</svg>`,
		w = size,
		h = size,
		tint = "currentColor",
		label = "",
	}
end

local function fmt_s(ms: number): string
	return string.format("%.2f", ms / 1000)
end

local function selected(source: any): string?
	local sel = source.selection and source.selection:get()
	return if type(sel) == "table" then sel[1] else nil
end

-- The top bar's button (32, as its neighbours): opens the timeline for this Design.
function M.Button(L: any, source: any, Kit: any): any
	local Ui = require("./pointer").ui
	local active = st("active", false)
	local label = "Motion timeline"
	return Ui.button {
		id = "timeline-toggle",
		label = label,
		tooltip = if Kit and Kit.tip then Kit.tip(L, label) else label,
		tooltip_placement = { side = "bottom", align = "end", offset = 8 },
		w = 32,
		h = 32,
		p = 0,
		rounded = 8,
		border = 0,
		items = "center",
		justify = "center",
		focus = { outline = 0 },
		color = function(): string
			return if active:get() == source.did then L.accent else L.muted
		end,
		bg = function(): string
			return if active:get() == source.did then L.accent_soft else "#00000000"
		end,
		hover = { bg = L.hover },
		on_click = function()
			if M.is_open(source.did) then
				M.close()
			else
				M.open(source.did)
			end
		end,
		svg(Ui, ICON.timeline, 16),
	}
end

local function icon_button(Ui: any, L: any, id: string, label: string, body: () -> string, on_click: () -> (), fill: boolean?): any
	return Ui.button {
		id = id,
		label = label,
		w = 28,
		h = 28,
		p = 0,
		rounded = 7,
		border = 0,
		items = "center",
		justify = "center",
		color = L.fg,
		bg = "#00000000",
		hover = { bg = L.hover },
		on_click = on_click,
		Ui.presence(body, function(which: string): any
			return svg(Ui, ICON[which], 15, fill and which ~= "pause")
		end, { items = "center", justify = "center" }),
	}
end

local function text(Ui: any, L: any, s: any, o: any?): any
	o = o or {}
	return Ui.text {
		s,
		text_size = o.size or 11,
		weight = o.weight,
		color = o.color or L.muted,
		w = o.w,
		shrink = 0,
		font = o.mono and "Roboto Mono" or nil,
	}
end

-- A key diamond on a lane at time `t`.
local function diamond(Ui: any, L: any, t: number, on: () -> boolean): any
	return Ui.div {
		absolute = true,
		left = function(): number
			local d = S.doc and S.doc.duration or 1
			return math.floor(t / d * LANE_W) - 5
		end,
		top = 3,
		w = 10,
		h = 10,
		color = function(): string
			return if on() then L.accent else L.fg
		end,
		pointer_events = "none",
		svg(Ui, ICON.diamond, 10, true),
	}
end

local function playhead(Ui: any, L: any, pos: any, h: number): any
	return Ui.div {
		absolute = true,
		top = 0,
		w = 1,
		h = h,
		bg = L.accent,
		pointer_events = "none",
		left = function(): number
			local d = S.doc and S.doc.duration or 1
			return math.floor(math.clamp(pos:get() / d, 0, 1) * LANE_W)
		end,
	}
end

-- A scrub surface: press and drag to seek.
local function scrub_area(Ui: any, props: any): any
	local down = false
	local function to(e: any)
		local d = S.doc and S.doc.duration or 1
		M.seek(math.clamp((e.local_x or 0) / LANE_W, 0, 1) * d)
	end
	props.on_press = function(e: any)
		down = true
		if S.playing then
			M.pause()
		end
		to(e)
	end
	props.on_pointer_move = function(e: any)
		if down then
			to(e)
		end
	end
	props.on_release = function(e: any)
		if down then
			down = false
			to(e)
		end
	end
	props.cursor = "ew_resize"
	return Ui.div(props)
end

local function next_ease(e: any): string
	local i = table.find(M.EASES, if type(e) == "string" then e else "linear") or 1
	return M.EASES[i % #M.EASES + 1]
end

-- What the lanes (one layer, or the ruler: every layer) are built from:
-- the duration and every key's time. Value edits keep it, so dragging a
-- field doesn't rebuild the lanes (and the field) under the pointer.
local function layout_sig(id: string?): string
	local d = S.doc
	if not d then
		return "-"
	end
	local parts = { tostring(d.duration) }
	if id then
		local tr = d.tracks[id]
		for _, prop in M.PROPS do
			local keys = tr and tr[prop]
			table.insert(parts, prop)
			for _, k in keys or {} do
				table.insert(parts, tostring(k.t))
			end
		end
	else
		for _, t in M.times(d) do
			table.insert(parts, tostring(t))
		end
	end
	return table.concat(parts, ",")
end

-- The floating timeline over the bottom of the board.
-- `left`: a function giving its x (the shell centres it).
function M.Panel(L: any, source: any, Kit: any, left: any, bottom: number?): any
	local Ui = require("./pointer").ui
	local active = st("active", false)
	local pos = st("pos", 0)
	local playing = st("playing", false)
	local rev = st("rev", 0)

	local function lane_row(id: string, prop: string): any
		local keyed = function(): boolean
			local _ = pos:get()
			return S.doc ~= nil and M.key_at(S.doc, id, prop, S.pos) ~= nil
		end
		local children = {}
		local tr = S.doc and S.doc.tracks[id]
		for _, k in (tr and tr[prop]) or {} do
			local kt = k.t
			table.insert(children, diamond(Ui, L, kt, function(): boolean
				return math.abs(pos:get() - kt) < 0.5
			end))
		end
		table.insert(children, playhead(Ui, L, pos, 16))
		local lane: any = {
			w = LANE_W,
			h = 16,
			rounded = 4,
			bg = L.field,
			shrink = 0,
		}
		for _, c in children do
			table.insert(lane, c)
		end
		return Ui.row {
			h = 26,
			gap = GAP,
			items = "center",
			text(Ui, L, M.LABEL[prop], { w = LABEL_W }),
			Ui.div {
				w = FIELD_W,
				shrink = 0,
				Kit.num(L, {
					id = `timeline-{prop}`,
					get = function(): number?
						local _ = pos:get()
						local _r = rev:get()
						if not S.doc then
							return nil
						end
						local v = M.value(S.doc.tracks[id] and S.doc.tracks[id][prop], S.pos, S.doc.ease)
						return if v == nil then M.REST[prop] else v
					end,
					set = function(n: number)
						M.edit(function(d)
							M.set_key(d, id, prop, S.pos, n)
						end)
					end,
					step = if prop == "opacity" then 0.01 elseif prop == "scale" then 0.01 else 1,
					min = if prop == "opacity" then 0 elseif prop == "scale" then 0 else nil,
					max = if prop == "opacity" then 1 else nil,
				}),
			},
			Ui.button {
				id = `timeline-key-{prop}`,
				label = `Add or remove {M.LABEL[prop]} key`,
				w = KEY_W,
				h = KEY_W,
				p = 0,
				rounded = 5,
				border = 0,
				items = "center",
				justify = "center",
				bg = "#00000000",
				hover = { bg = L.hover },
				color = function(): string
					return if keyed() then L.accent else L.faint
				end,
				on_click = function()
					M.edit(function(d)
						if not M.remove_key(d, id, prop, S.pos) then
							local v = M.value(d.tracks[id] and d.tracks[id][prop], S.pos, d.ease)
							M.set_key(d, id, prop, S.pos, if v == nil then M.REST[prop] else v)
						end
					end)
				end,
				Ui.presence(function(): string
					return if keyed() then "on" else "off"
				end, function(which: string): any
					return svg(Ui, ICON.diamond, 12, which == "on")
				end, { items = "center", justify = "center" }),
			},
			scrub_area(Ui, lane),
		}
	end

	local function lanes(key: string): any
		local id = string.match(key, "^(.-)|") or ""
		local rows: any = { gap = 0, w_full = true }
		if id == "" then
			table.insert(rows, Ui.row {
				h = 26,
				items = "center",
				text(Ui, L, "Select a layer to animate it.", { color = L.faint }),
			})
			return Ui.column(rows)
		end
		for _, prop in M.PROPS do
			table.insert(rows, lane_row(id, prop))
		end
		return Ui.column(rows)
	end

	local function ease_label(): string
		local _ = rev:get()
		local _p = pos:get()
		local id = selected(source)
		if S.doc and id then
			for _, prop in M.PROPS do
				local k = M.key_at(S.doc, id, prop, S.pos)
				if k then
					return if type(k.ease) == "table" then "Custom" else (k.ease or S.doc.ease)
				end
			end
		end
		return (S.doc and type(S.doc.ease) == "string" and S.doc.ease) or "out"
	end

	local function pill(id: string, label: any, on_click: () -> ()): any
		return Ui.button {
			id = id,
			label = if type(label) == "string" then label else id,
			h = 24,
			px = 8,
			rounded = 6,
			border = 0,
			items = "center",
			bg = L.field,
			hover = { bg = L.hover },
			color = L.fg,
			on_click = on_click,
			Ui.text { label, text_size = 11, weight = 500 },
		}
	end

	local presets_row = {}
	for _, pr in M.PRESETS do
		table.insert(presets_row, pill(`timeline-preset-{pr.id}`, pr.label, function()
			local id = selected(source)
			if id then
				M.edit(function(d)
					M.preset(d, id, pr.id, S.pos)
				end)
			end
		end))
	end

	local panel = Kit.island(L, {
		id = "timeline-panel",
		left = left,
		bottom = bottom or 64,
		w = W,
		p = 12,
		gap = 6,
		rounded = 12,
		direction = "column",
		-- transport, time, duration, loop, ease, close
		Ui.row {
			w_full = true,
			h = 28,
			gap = 4,
			items = "center",
			icon_button(Ui, L, "timeline-rewind", "Rewind", function(): string
				return "rewind"
			end, M.rewind, true),
			icon_button(Ui, L, "timeline-play", "Play or pause", function(): string
				return if playing:get() then "pause" else "play"
			end, M.toggle_play, true),
			Ui.text {
				function(): string
					local d = S.doc and S.doc.duration or 0
					local _ = rev:get()
					return `{fmt_s(pos:get())} / {fmt_s(d)} s`
				end,
				text_size = 11,
				font = "Roboto Mono",
				color = L.fg,
				w = 104,
				shrink = 0,
			},
			Ui.div {
				w = 84,
				shrink = 0,
				Kit.num(L, {
					id = "timeline-duration",
					label = "D",
					tip = "Duration (s)",
					unit = "s",
					step = 0.05,
					min = M.MIN_DURATION / 1000,
					max = M.MAX_DURATION / 1000,
					get = function(): number?
						local _ = rev:get()
						return if S.doc then S.doc.duration / 1000 else nil
					end,
					set = function(n: number)
						if not S.doc then
							return
						end
						-- (keys scale with the duration: so does the playhead,
						-- keeping the pose it shows)
						local f, at = S.doc.duration, S.pos
						M.edit(function(d)
							M.set_duration(d, n * 1000, true)
						end)
						if S.doc then
							M.seek(at * S.doc.duration / f)
						end
					end,
				}),
			},
			Kit.check(L, {
				id = "timeline-loop",
				label = "Loop",
				get = function(): boolean?
					local _ = rev:get()
					return S.doc ~= nil and S.doc.loop == true
				end,
				set = function(on: boolean)
					M.edit(function(d)
						d.loop = on
					end)
					if S.playing then
						-- (keep the place; a loop run restarts from it)
						M.pause()
						M.play()
					end
				end,
			}),
			Ui.button {
				id = "timeline-ease",
				label = "Ease of the keys at the playhead",
				h = 24,
				px = 8,
				rounded = 6,
				border = 0,
				items = "center",
				bg = L.field,
				hover = { bg = L.hover },
				color = L.fg,
				on_click = function()
					local id = selected(source)
					M.edit(function(d)
						local e = next_ease(ease_label())
						if not id or M.set_ease(d, id, S.pos, e) == 0 then
							d.ease = e
						end
					end)
				end,
				Ui.text { function(): string
					return "Ease " .. ease_label()
				end, text_size = 11, weight = 500 },
			},
			Ui.div { grow = 1 },
			icon_button(Ui, L, "timeline-close", "Close timeline", function(): string
				return "close"
			end, M.close),
		},
		-- ruler: scrub anywhere
		Ui.row {
			h = 14,
			gap = GAP,
			items = "center",
			Ui.div { w = LABEL_W + FIELD_W + KEY_W + 2 * GAP, shrink = 0 },
			scrub_area(Ui, {
				w = LANE_W,
				h = 14,
				shrink = 0,
				Ui.presence(function(): string
					local _ = rev:get()
					return layout_sig(nil)
				end, function(): any
					local marks: any = { w = LANE_W, h = 14 }
					if S.doc then
						for _, t in M.times(S.doc) do
							table.insert(marks, Ui.div {
								absolute = true,
								left = math.floor(t / S.doc.duration * LANE_W),
								top = 9,
								w = 1,
								h = 5,
								bg = L.faint,
								pointer_events = "none",
							})
						end
					end
					table.insert(marks, playhead(Ui, L, pos, 14))
					return Ui.div(marks)
				end, { w = LANE_W, h = 14 }),
			}),
		},
		-- one lane per property of the selected layer
		Ui.presence(function(): string
			local _ = rev:get()
			local id = selected(source) or ""
			return `{id}|{layout_sig(id)}`
		end, lanes, { w_full = true }),
		Ui.row { gap = 4, items = "center", h = 26, table.unpack(presets_row) },
	})

	return Ui.show(function(): boolean
		return active:get() == source.did
	end, panel)
end

return M
