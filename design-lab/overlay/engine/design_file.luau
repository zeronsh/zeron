--!nonstrict
local SavedNames = require("./saved_names")
-- design files in and out of Vu's `.zdesign`.
--
--   local the file format = require("./engine/design_file")
--   local design, warnings = the file format.fromDesignFile(doc, opts?)
--   local file, warnings = the file format.toDesignFile(design, opts?)
--
-- `fromDesignFile` takes a decoded value: a classic design file document (`version` 2.x,
-- `children` = nodes), a paged one (2.26: `children` = pages), an example
-- (a list of root nodes, usually without ids), a single node, or a
-- `.zdesign` (handed back as a copy). It returns a design table (nil when
-- the value is none of those) and a list of warning strings.
--
-- What Vu has no form for is kept so `toDesignFile` gives it back: a node's keys
-- Vu doesn't read stay on the node as they are; a conversion that loses
-- something keeps the original under the node's the saved key key, with the Vu
-- value it became, and the original is written back while the Vu value is
-- still that one. Vu-only keys (prototypes, locks, variant sets) travel in
-- the file format as `metadata.vu`. Nothing in a document is fetched, run or obeyed:
-- shaders and scripts stay inert data, text is only text.
--
-- Ids: a node keeps its the file format id; a missing, duplicate or slash id gets a
-- new one made from opts.seed, the root's content and the node's place
-- (the same input gives the same ids). A reusable node Vu can't make a
-- Component of (a ref, a shape, a text) becomes a frame Component with the
-- node inside as `<id>-in`; overrides of it are keyed through that id.
-- Warnings are strings, one per kind ("… (12x: id, id, …)").
--
-- Drawn as the reference editor draws it: a path without a viewBox gets its geometry's
-- tight bounds; `fill_container(N)` outside a layout (a root, an absolute
-- node, a Component on a board) and `fit_content(N)` with nothing to fit
-- take N, and an Instance in a layout of such a Component fills again; a
-- text sized without a textGrowth grows ("auto"); an alias to a variable
-- that changes with modes keeps one value per mode. Notes and prompts are
-- cards with their text, which stays editable and goes back to the file format;
-- scripts, browsers and other nodes Vu has no form for are labelled frames
-- of their size (their file, inputs, address). All of it is Vu-only: the
-- export writes the original keys back while Vu still has those values.
--
-- opts (fromDesignFile):
--   asset(url) -> string?         remaps an image fill's url
--   shader(name, shader) -> url?  a still image to show for a shader fill
--                                 (the shader is kept and written back)
--   script(uri, node) -> url?     a still image for a script node
--   preview(uri, node) -> nodes?  native layers from a trusted renderer
--   seed: string                  ids made for id-less nodes depend on it
--                                 and the node's place only (default the saved key)
--   taken: {[id]=true} | (id)->bool   ids already used where it goes
--   page: id | name | index       paged documents: only that page
--   decode(text) -> value         when `doc` is JSON text
-- opts (toDesignFile):
--   form: "classic" | "pages" | "example"   (default: the form it came in,
--                                 pages for a design made in Vu)
--   vuMeta: false                 drop Vu-only data instead of keeping it

local U = require("./util")

local M = {}

M.VERSION = "2.26"
M.STASH = SavedNames.KEY

-- ── small helpers ───────────────────────────────────────────────────────

local copy = U.deep_copy
local equal = U.equal

local function is_list(t: any): boolean
	return type(t) == "table" and t[1] ~= nil
end

local function list(v: any): { any }
	if v == nil then
		return {}
	end
	if type(v) == "table" and (next(v) == nil or v[1] ~= nil) then
		return v
	end
	return { v }
end

local function sorted_keys(t: any): { string }
	local ks = {}
	for k in t do
		if type(k) == "string" then
			table.insert(ks, k)
		end
	end
	table.sort(ks)
	return ks
end

local function split(s: string, sep: string): { string }
	local out = {}
	for part in string.gmatch(s, "[^" .. sep .. "]+") do
		table.insert(out, part)
	end
	return out
end

local function empty(t: any): boolean
	return type(t) ~= "table" or next(t) == nil
end

-- FNV-1a, 32 bits, without leaving exact doubles.
local function hash(s: string): number
	local h = 2166136261
	for i = 1, #s do
		h = bit32.bxor(h, string.byte(s, i))
		h = (h * 403 + bit32.lshift(h, 24)) % 4294967296
	end
	return h
end

local ALPHA = "abcdefghijklmnopqrstuvwxyz0123456789"
local function base36(n: number, len: number): string
	local out = {}
	for _ = 1, len do
		local d = n % 36
		table.insert(out, string.sub(ALPHA, d + 1, d + 1))
		n = math.floor(n / 36)
	end
	return table.concat(out)
end

-- A value's fingerprint (canonical JSON-ish text, two hashes): what a
-- kept original was converted to, without a second copy of it.
local function canon(v: any, out: { string })
	local t = type(v)
	if t == "table" then
		if v[1] ~= nil then
			table.insert(out, "[")
			for _, x in v do
				canon(x, out)
				table.insert(out, ",")
			end
			table.insert(out, "]")
		else
			local ks = {}
			for k in v do
				table.insert(ks, tostring(k))
			end
			table.sort(ks)
			table.insert(out, "{")
			for _, k in ks do
				table.insert(out, k)
				table.insert(out, ":")
				canon(v[k], out)
				table.insert(out, ",")
			end
			table.insert(out, "}")
		end
	elseif t == "number" then
		table.insert(out, string.format("%.17g", v))
	elseif t == "string" then
		table.insert(out, string.format("%q", v))
	else
		table.insert(out, tostring(v))
	end
end
local function print_hash(v: any): string
	local out = {}
	canon(v, out)
	local s = table.concat(out)
	return "#" .. base36(hash(s), 7) .. base36(hash("\1" .. s), 7)
end
-- Whether `v` is what `w` (a value or a fingerprint) recorded.
local function same_as(v: any, w: any): boolean
	if type(w) == "string" and string.sub(w, 1, 1) == "#" and #w == 15 then
		return v ~= nil and print_hash(v) == w
	end
	return equal(v, w)
end

local function valid_id(id: any): boolean
	return type(id) == "string" and id ~= "" and string.find(id, "/", 1, true) == nil and #id <= 128
end

-- Warnings, grouped by kind so 300 shaders make one line.
local function warner()
	local self = { kinds = {}, order = {} }
	function self.add(kind: string, msg: string, id: any?)
		local k = self.kinds[kind]
		if not k then
			k = { msg = msg, ids = {}, n = 0 }
			self.kinds[kind] = k
			table.insert(self.order, kind)
		end
		k.n += 1
		if id ~= nil and #k.ids < 5 then
			table.insert(k.ids, tostring(id))
		end
	end
	function self.list(): { string }
		local out = {}
		for _, kind in self.order do
			local k = self.kinds[kind]
			local s = k.msg
			if k.n > 1 then
				s ..= ` ({k.n}x`
				if #k.ids > 0 then
					s ..= ": " .. table.concat(k.ids, ", ") .. (if k.n > #k.ids then ", …" else "")
				end
				s ..= ")"
			elseif #k.ids > 0 then
				s ..= ` ({k.ids[1]})`
			end
			table.insert(out, s)
		end
		return out
	end
	return self
end

-- ── shared tables ───────────────────────────────────────────────────────

-- Kept on the Instance / wrapper itself, the rest are a Component's.
local COMMON = { id = true, name = true, x = true, y = true, absolute = true, rotation = true, flipX = true, flipY = true, opacity = true, inProgress = true, enabled = true, theme = true }
local STROKE_KEYS = { "stroke", "strokeWidth", "strokeAlignment", "strokeLinecap", "strokeLinejoin", "strokeDash" }
local ALIGN_IN = { inner = "inside", outer = "outside", center = "center", inside = "inside", outside = "outside" }
local ALIGN_OUT = { inside = "inner", outside = "outer", center = "center" }
-- Node keys only Vu reads: carried in the file format as metadata.vu.
local VU_ONLY = { interactions = true, states = true, overflow = true, overlay = true, scroll = true, match = true, locked = true, inProgressBy = true, lint = true, lintIgnore = true, props = true }
-- the file format keys a Vu key turns back into (what a kept original replaces).
local PRODUCES = {
	stroke = STROKE_KEYS,
	icon = { "icon", "library", "iconFontFamily", "iconFontName" },
	absolute = { "layoutPosition" },
	inProgress = { "placeholder" },
}
-- the file format node types Vu draws as they are.
local SAME = { frame = true, rectangle = true, ellipse = true, polygon = true, path = true, text = true, icon = true }
local VU_TYPES = { frame = true, instance = true, rectangle = true, text = true, ellipse = true, polygon = true, path = true, icon = true }
local DOC_KEYS = { version = true, children = true, themes = true, variables = true, imports = true }
local VU_DOC_KEYS = { version = true, children = true, themes = true, tokens = true, pages = true, [M.STASH] = true }
local Pages = require("./doc_pages")

-- ── icons ───────────────────────────────────────────────────────────────

local function kebab(s: string): string
	return (string.gsub(string.gsub(string.lower(s), "[_%s]+", "-"), "[^%w%-]", ""))
end

-- the format's library + icon as Vu's Iconify "set:name".
local function icon_in(lib: any, name: any): (string?, string?)
	if type(name) ~= "string" or name == "" then
		return nil, nil
	end
	if string.match(name, "^[%w%-]+:[%w%-]+$") then
		return name, nil
	end
	if string.sub(name, 1, 1) == "$" or (type(lib) == "string" and string.sub(lib, 1, 1) == "$") then
		return nil, "an icon chosen by a variable can't be shown"
	end
	local l = if type(lib) == "string" then string.lower(lib) else "lucide"
	local n = kebab(name)
	if l == "lucide" or l == "" then
		return "lucide:" .. n, nil
	elseif l == "feather" then
		return "feather:" .. n, nil
	elseif l == "phosphor" then
		return "ph:" .. n, nil
	elseif l == "material symbols outlined" then
		return "material-symbols:" .. n, nil
	elseif l == "material symbols rounded" then
		return "material-symbols:" .. n .. "-rounded", nil
	elseif l == "material symbols sharp" then
		return "material-symbols:" .. n .. "-sharp", nil
	end
	return kebab(l) .. ":" .. n, `icon library "{tostring(lib)}" isn't known; drawn from the Iconify set "{kebab(l)}"`
end

local function icon_out(full: any): (string?, string?, string?)
	if type(full) ~= "string" then
		return nil, nil, nil
	end
	local set, n = string.match(full, "^([%w%-]+):([%w%-]+)$")
	if not set then
		return nil, full, nil
	end
	if set == "lucide" then
		return "lucide", n, nil
	elseif set == "feather" then
		return "feather", n, nil
	elseif set == "ph" then
		return "phosphor", n, nil
	elseif set == "material-symbols" then
		local lib = "Material Symbols Outlined"
		if string.match(n, "%-rounded$") then
			lib, n = "Material Symbols Rounded", string.sub(n, 1, -9)
		elseif string.match(n, "%-sharp$") then
			lib, n = "Material Symbols Sharp", string.sub(n, 1, -7)
		end
		n = string.gsub(n, "%-outline$", "")
		return lib, (string.gsub(n, "%-", "_")), nil
	end
	return set, n, `icon set "{set}" has no the file format library; written as library "{set}"`
end
M.icon_in = icon_in
M.icon_out = icon_out

-- ── paints ──────────────────────────────────────────────────────────────

local function basename(url: any): string
	if type(url) ~= "string" then
		return "shader"
	end
	local b = string.match(url, "([^/\\?#]+)[?#]?[^/\\]*$") or url
	return (string.gsub(b, "%.[%w]+$", ""))
end

local function call(f: any, ...): any
	if type(f) ~= "function" then
		return nil
	end
	local ok, r = pcall(f, ...)
	if ok and type(r) == "string" and r ~= "" then
		return r
	end
	return nil
end

-- A fill (or stroke fill) value as Vu draws it.
local function fills_in(v: any, ctx: any, id: any): any
	if type(v) ~= "table" then
		return v
	end
	local single = not is_list(v) and next(v) ~= nil
	local out = {}
	for _, p in list(v) do
		local np = p
		if type(p) == "table" then
			if p.type == "image" then
				local m = if type(p.url) == "string" then call(ctx.opts.asset, p.url) else nil
				if m and m ~= p.url then
					np = copy(p)
					np.url = m
					np[M.STASH] = { url = p.url, as = m }
				end
			elseif p.type == "shader" then
				local fb = call(ctx.opts.shader, basename(p.url), copy(p))
				if fb then
					np = { type = "image", url = fb, mode = "cover", enabled = p.enabled, opacity = p.opacity, blendMode = p.blendMode }
					np[M.STASH] = { shader = copy(p), as = fb }
				else
					ctx.W.add("shader-fill", "shader fill kept inert (no still image for it)", id)
				end
			elseif p.type == "mesh_gradient" then
				local cs = list(p.colors)
				local a, b = cs[1], cs[#cs]
				if a ~= nil then
					local stops = { { color = a, position = 0 }, { color = b, position = 1 } }
					np = { type = "gradient", gradientType = "linear", rotation = 225, colors = stops, enabled = p.enabled, opacity = p.opacity, blendMode = p.blendMode }
					np[M.STASH] = { mesh = copy(p), as = copy(stops) }
					ctx.W.add("mesh", "mesh gradient drawn as a linear gradient of its corner colors", id)
				end
			end
		end
		table.insert(out, np)
	end
	if single then
		return out[1]
	end
	return out
end

local function fills_out(v: any): any
	if type(v) ~= "table" then
		return v
	end
	local single = not is_list(v) and next(v) ~= nil
	local out = {}
	for _, p in list(v) do
		local np = p
		if type(p) == "table" then
			np = copy(p)
			local s = np[M.STASH]
			np[M.STASH] = nil
			if type(s) == "table" then
				if s.shader ~= nil and p.type == "image" and p.url == s.as then
					np = copy(s.shader)
					np.enabled, np.opacity, np.blendMode = p.enabled, p.opacity, p.blendMode
				elseif s.mesh ~= nil and p.type == "gradient" and equal(p.colors, s.as) then
					np = copy(s.mesh)
					np.enabled, np.opacity, np.blendMode = p.enabled, p.opacity, p.blendMode
				elseif s.url ~= nil and p.type == "image" and p.url == s.as then
					np.url = s.url
				end
			end
		end
		table.insert(out, np)
	end
	if single then
		return out[1]
	end
	return out
end

-- ── strokes ─────────────────────────────────────────────────────────────

local function classic_stroke(s: any): boolean
	return type(s) == "table" and not is_list(s) and s.type == nil
		and (next(s) == nil or s.thickness ~= nil or s.align ~= nil or s.fill ~= nil or s.join ~= nil or s.cap ~= nil or s.dashPattern ~= nil)
end

local function has_stroke(p: any): boolean
	for _, k in STROKE_KEYS do
		if p[k] ~= nil then
			return true
		end
	end
	return false
end

-- the format's stroke keys (either form) as Vu's stroke object; `base` = what an
-- override's target has (the file format props). Returns the object and whether it
-- changed form (then the original keys are kept).
local function stroke_in(p: any, base: any?): (any, boolean)
	local s = p.stroke
	local sep = false
	for i = 2, #STROKE_KEYS do
		if p[STROKE_KEYS[i]] ~= nil then
			sep = true
		end
	end
	if classic_stroke(s) and not sep then
		return s, false
	end
	local out
	if classic_stroke(s) then
		out = copy(s)
	elseif s ~= nil then
		out = { fill = copy(s) }
	elseif base and has_stroke(base) then
		out = copy((stroke_in(base, nil)))
	else
		out = {}
	end
	if p.strokeWidth ~= nil then
		out.thickness = copy(p.strokeWidth)
	end
	if p.strokeAlignment ~= nil then
		out.align = ALIGN_IN[p.strokeAlignment] or p.strokeAlignment
	end
	if p.strokeLinecap ~= nil then
		out.cap = p.strokeLinecap
	end
	if p.strokeLinejoin ~= nil then
		out.join = p.strokeLinejoin
	end
	if p.strokeDash ~= nil then
		out.dashPattern = copy(p.strokeDash)
	end
	return out, true
end

local function stroke_out(s: any, form: string, into: any)
	if type(s) ~= "table" then
		into.stroke = s
		return
	end
	if form == "object" then
		into.stroke = s
		return
	end
	if s.fill ~= nil then
		into.stroke = s.fill
	end
	if s.thickness ~= nil then
		into.strokeWidth = s.thickness
	end
	if s.align ~= nil then
		into.strokeAlignment = ALIGN_OUT[s.align] or s.align
	end
	if s.cap ~= nil then
		into.strokeLinecap = s.cap
	end
	if s.join ~= nil then
		into.strokeLinejoin = s.join
	end
	if s.dashPattern ~= nil then
		into.strokeDash = s.dashPattern
	end
end

-- ── path bounds ─────────────────────────────────────────────────────────

-- The tight bounds of an SVG path (the file format maps them onto the node's box when
-- it has no viewBox; Vu draws a path without one at its own coordinates).
-- nil when the geometry has no points or doesn't parse.
local function path_bounds(d: string): (number?, number?, number?, number?)
	local i, n = 1, #d
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	local function add(x: number, y: number)
		if x < x0 then x0 = x end
		if x > x1 then x1 = x end
		if y < y0 then y0 = y end
		if y > y1 then y1 = y end
	end
	local function skip()
		local _, e = string.find(d, "^[%s,]*", i)
		i = (e :: number) + 1
	end
	local function num(): number?
		skip()
		local s, e = string.find(d, "^[%+%-]?%d*%.?%d+[eE][%+%-]?%d+", i)
		if not s then
			s, e = string.find(d, "^[%+%-]?%d*%.?%d+", i)
		end
		if not s then
			s, e = string.find(d, "^[%+%-]?%d+%.", i)
		end
		if not s then
			return nil
		end
		i = (e :: number) + 1
		return tonumber(string.sub(d, s, e))
	end
	local function flag(): boolean?
		skip()
		local c = string.sub(d, i, i)
		if c == "0" or c == "1" then
			i += 1
			return c == "1"
		end
		return nil
	end
	-- extremes of one axis of a cubic / quadratic segment
	local function cubic(p0: number, p1: number, p2: number, p3: number, out: { number })
		local a, b, c = (p1 - p0) - 2 * (p2 - p1) + (p3 - p2), 2 * ((p2 - p1) - (p1 - p0)), p1 - p0
		local ts = {}
		if math.abs(a) < 1e-12 then
			if math.abs(b) > 1e-12 then
				table.insert(ts, -c / b)
			end
		else
			local disc = b * b - 4 * a * c
			if disc >= 0 then
				local r = math.sqrt(disc)
				table.insert(ts, (-b + r) / (2 * a))
				table.insert(ts, (-b - r) / (2 * a))
			end
		end
		for _, t in ts do
			if t > 0 and t < 1 then
				local u = 1 - t
				table.insert(out, u * u * u * p0 + 3 * u * u * t * p1 + 3 * u * t * t * p2 + t * t * t * p3)
			end
		end
	end
	local function curve(xs: { number }, ys: { number })
		local ex, ey = {}, {}
		if #xs == 4 then
			cubic(xs[1], xs[2], xs[3], xs[4], ex)
			cubic(ys[1], ys[2], ys[3], ys[4], ey)
		else
			-- a quadratic as the cubic it is
			local function lift(p0, p1, p2)
				return { p0, p0 + 2 / 3 * (p1 - p0), p2 + 2 / 3 * (p1 - p2), p2 }
			end
			local cx, cy = lift(xs[1], xs[2], xs[3]), lift(ys[1], ys[2], ys[3])
			cubic(cx[1], cx[2], cx[3], cx[4], ex)
			cubic(cy[1], cy[2], cy[3], cy[4], ey)
		end
		add(xs[#xs], ys[#ys])
		-- an extreme on one axis with the other at its end points' range
		for _, x in ex do
			add(x, ys[#ys])
		end
		for _, y in ey do
			add(xs[#xs], y)
		end
	end
	local function arc(ax: number, ay: number, rx: number, ry: number, phi: number, large: boolean, sweep: boolean, bx: number, by: number)
		rx, ry = math.abs(rx), math.abs(ry)
		if rx == 0 or ry == 0 or (ax == bx and ay == by) then
			add(bx, by)
			return
		end
		local p = math.rad(phi)
		local co, si = math.cos(p), math.sin(p)
		local dx, dy = (ax - bx) / 2, (ay - by) / 2
		local xp, yp = co * dx + si * dy, -si * dx + co * dy
		local lam = xp * xp / (rx * rx) + yp * yp / (ry * ry)
		if lam > 1 then
			local s = math.sqrt(lam)
			rx, ry = rx * s, ry * s
		end
		local den = rx * rx * yp * yp + ry * ry * xp * xp
		local k = if den > 0 then math.sqrt(math.max(0, (rx * rx * ry * ry - den) / den)) else 0
		if large == sweep then
			k = -k
		end
		local cxp, cyp = k * rx * yp / ry, -k * ry * xp / rx
		local cx, cy = co * cxp - si * cyp + (ax + bx) / 2, si * cxp + co * cyp + (ay + by) / 2
		local function ang(ux, uy, vx, vy)
			return math.atan2(ux * vy - uy * vx, ux * vx + uy * vy)
		end
		local ux, uy = (xp - cxp) / rx, (yp - cyp) / ry
		local t1 = ang(1, 0, ux, uy)
		local dt = ang(ux, uy, (-xp - cxp) / rx, (-yp - cyp) / ry)
		if not sweep and dt > 0 then
			dt -= 2 * math.pi
		elseif sweep and dt < 0 then
			dt += 2 * math.pi
		end
		for s = 1, 48 do
			local t = t1 + dt * s / 48
			local ex, ey = rx * math.cos(t), ry * math.sin(t)
			add(co * ex - si * ey + cx, si * ex + co * ey + cy)
		end
	end
	local cx, cy, sx, sy = 0, 0, 0, 0
	local qx, qy, kx, ky = 0, 0, 0, 0 -- last quadratic / cubic control
	local cmd: string? = nil
	local last = ""
	local count = 0
	while count < 200000 do
		count += 1
		skip()
		if i > n then
			break
		end
		local ch = string.sub(d, i, i)
		if string.find(ch, "^%a") then
			cmd = ch
			i += 1
			if ch == "Z" or ch == "z" then
				cx, cy = sx, sy
				last = "Z"
				continue
			end
		elseif cmd == nil or cmd == "Z" or cmd == "z" then
			return nil
		end
		local c = cmd :: string
		local up = string.upper(c)
		local rel = c ~= up
		local ox, oy = if rel then cx else 0, if rel then cy else 0
		if up == "M" or up == "L" or up == "T" then
			local x, y = num(), num()
			if x == nil or y == nil then
				return nil
			end
			x, y = (x :: number) + ox, (y :: number) + oy
			if up == "T" then
				local px, py = cx, cy
				if last == "Q" or last == "T" then
					px, py = 2 * cx - qx, 2 * cy - qy
				end
				curve({ cx, px, x }, { cy, py, y })
				qx, qy = px, py
			else
				add(x, y)
			end
			cx, cy = x, y
			if up == "M" then
				sx, sy = x, y
				cmd = if rel then "l" else "L"
			end
			last = up
		elseif up == "H" or up == "V" then
			local v = num()
			if v == nil then
				return nil
			end
			if up == "H" then
				cx = (v :: number) + ox
			else
				cy = (v :: number) + oy
			end
			add(cx, cy)
			last = up
		elseif up == "C" or up == "S" then
			local a, b, e, f
			if up == "C" then
				a, b = num(), num()
				if a == nil or b == nil then
					return nil
				end
				a, b = (a :: number) + ox, (b :: number) + oy
			else
				a, b = cx, cy
				if last == "C" or last == "S" then
					a, b = 2 * cx - kx, 2 * cy - ky
				end
			end
			local c2x, c2y = num(), num()
			e, f = num(), num()
			if c2x == nil or c2y == nil or e == nil or f == nil then
				return nil
			end
			c2x, c2y, e, f = (c2x :: number) + ox, (c2y :: number) + oy, (e :: number) + ox, (f :: number) + oy
			curve({ cx, a, c2x, e }, { cy, b, c2y, f })
			kx, ky = c2x, c2y
			cx, cy = e, f
			last = up
		elseif up == "Q" then
			local a, b, e, f = num(), num(), num(), num()
			if a == nil or b == nil or e == nil or f == nil then
				return nil
			end
			a, b, e, f = (a :: number) + ox, (b :: number) + oy, (e :: number) + ox, (f :: number) + oy
			curve({ cx, a, e }, { cy, b, f })
			qx, qy = a, b
			cx, cy = e, f
			last = "Q"
		elseif up == "A" then
			local rx, ry, rot = num(), num(), num()
			local large, sweep = flag(), flag()
			local e, f = num(), num()
			if rx == nil or ry == nil or rot == nil or large == nil or sweep == nil or e == nil or f == nil then
				return nil
			end
			e, f = (e :: number) + ox, (f :: number) + oy
			arc(cx, cy, rx :: number, ry :: number, rot :: number, large :: boolean, sweep :: boolean, e, f)
			cx, cy = e, f
			last = "A"
		else
			return nil
		end
		if last ~= "M" and count == 1 then
			return nil
		end
	end
	if x0 == math.huge then
		return nil
	end
	return x0, y0, x1, y1
end
M.path_bounds = path_bounds

local function round6(v: number): number
	return math.floor(v * 1e6 + 0.5) / 1e6
end

-- The viewBox the reference editor gives a path without one: its geometry's tight bounds
-- (a flat side is centred in the box).
local function tight_view_box(geometry: any): { number }?
	if type(geometry) ~= "string" or #geometry > 200000 then
		return nil
	end
	local x0, y0, x1, y1 = path_bounds(geometry)
	if x0 == nil then
		return nil
	end
	local w, h = (x1 :: number) - x0, (y1 :: number) - (y0 :: number)
	local x, y = x0 :: number, y0 :: number
	if w <= 1e-9 then
		x, w = x - 0.5, 1
	end
	if h <= 1e-9 then
		y, h = y - 0.5, 1
	end
	return { round6(x), round6(y), round6(w), round6(h) }
end
M.tight_view_box = tight_view_box

-- ── fromDesignFile ─────────────────────────────────────────────────────────────

local function sizing_in(v: any): (any, boolean)
	if type(v) == "string" then
		local kind = string.match(v, "^(fill_container)%s*%(.*%)$") or string.match(v, "^(fit_content)%s*%(.*%)$")
		if kind then
			return kind, true
		end
	end
	return v, false
end

-- The size in a sizing's parentheses ("fill_container(640)" -> 640).
local function fallback_of(v: any): number?
	if type(v) ~= "string" then
		return nil
	end
	local n = tonumber(string.match(v, "^[%a_]+%s*%(%s*([%d%.]+)%s*%)$"))
	if n and n >= 0 and n == n then
		return n
	end
	return nil
end

local function is_zdesign(doc: any): boolean
	if type(doc) ~= "table" or is_list(doc) then
		return false
	end
	if doc.tokens ~= nil then
		return true
	end
	if type(doc.version) == "string" and string.match(doc.version, "^2%.") then
		return false
	end
	if doc.variables ~= nil or doc.imports ~= nil then
		return false
	end
	local found = false
	local function walk(l)
		for _, n in list(l) do
			if type(n) == "table" then
				if n.type == "instance" then
					found = true
					return
				end
				if n.type == "ref" or n.type == "page" or n.type == "group" or n.type == "icon_font" then
					return
				end
				walk(n.children)
			end
		end
	end
	walk(doc.children)
	return found or doc.version == "1.0"
end

local Imp = {}
Imp.__index = Imp
local Exp = {}
Exp.__index = Exp
local stroke_form: (any, string) -> string

function Imp:stash(out: any): any
	local s = out[M.STASH]
	if type(s) ~= "table" then
		s = {}
		out[M.STASH] = s
	end
	return s
end

-- Keeps the file format keys a Vu key replaced: written back while `vu_key` holds `was`.
function Imp:keep(out: any, vu_key: string, was: any, file_fields: any)
	local s = self:stash(out)
	s.keep = s.keep or {}
	s.keep[vu_key] = { w = copy(was), p = copy(file_fields) }
end

function Imp:taken(id: string): boolean
	if self.used[id] then
		return true
	end
	local t = self.opts.taken
	if type(t) == "table" then
		return t[id] ~= nil
	elseif type(t) == "function" then
		local ok, r = pcall(t, id)
		return ok and r == true
	end
	return false
end

function Imp:gen(path: string): string
	local seed = if type(self.opts.seed) == "string" then self.opts.seed else SavedNames.KEY
	local k = 0
	while true do
		local id = base36(hash(seed .. "\0" .. path .. (if k > 0 then "#" .. k else "")), 6)
		if not self:taken(id) then
			return id
		end
		k += 1
	end
end

-- A short print of a root's content: ids made under different roots of the
-- same shape (two examples) differ.
local function print_of(n: any): string
	local parts, size = {}, 0
	local function go(x, depth)
		if size > 4096 or depth > 32 or type(x) ~= "table" then
			return
		end
		for _, k in { "type", "name", "content", "url", "geometry", "icon", "fill" } do
			local v = x[k]
			if type(v) == "table" then
				v = v.url or v.color or v.type
			end
			if type(v) == "string" or type(v) == "number" then
				local s = tostring(v)
				table.insert(parts, s)
				size += #s
			end
		end
		for _, c in list(x.children) do
			go(c, depth + 1)
		end
	end
	go(n, 0)
	return base36(hash(table.concat(parts, "\0")), 6)
end

-- Ids for every node (pages' children too), first come first kept.
function Imp:assign(nodes: any, path: string, parent: any?)
	for i, n in list(nodes) do
		if type(n) == "table" then
			local p = path .. "." .. (i - 1)
			if path == "" then
				p = print_of(n) .. p
			end
			local id = n.id
			local vid
			if valid_id(id) and not self:taken(id) then
				vid = id
			else
				vid = self:gen(p .. ":" .. tostring(n.type) .. ":" .. tostring(n.name))
				if id ~= nil then
					self.W.add("id", "an id was taken or not usable; the node got a new one (the old one is kept for the file format)", id)
				end
			end
			self.used[vid] = true
			self.vid[n] = vid
			self.parent_of[n] = parent or false
			if valid_id(id) and self.by_id[id] == nil then
				self.by_id[id] = n
			end
			if id ~= vid and type(id) == "string" then
				self.design_file_of[vid] = id
			end
			self:assign(n.children, p, n)
		end
	end
end

-- Whether a file node lays its children out (the format's frames and variants do
-- unless `layout` is "none"; a ref with children as its Component's root).
function Imp:lays_out(p: any): boolean
	if type(p) ~= "table" then
		return false
	end
	local t, layout = p.type, p.layout
	if t == "ref" then
		local e, base = self:eff(p)
		t, layout = base, e.layout
	end
	return (t == "frame" or t == "variants") and layout ~= "none"
end

-- Whether a file node is placed by its parent's layout: false for a root or
-- an absolute node, nil when it isn't known (inside a ref's overrides).
function Imp:flows(n: any): boolean?
	local p = self.parent_of[n]
	if p == nil then
		return nil
	end
	local lp = n.layoutPosition
	if lp == nil and n.type == "ref" then
		lp = (self:eff(n)).layoutPosition
	end
	if lp == "absolute" or p == false then
		return false
	end
	return self:lays_out(p)
end

-- Whether a node has a child fit_content counts on axis `k` (shown, in
-- the layout, not filling).
function Imp:counts(n: any, k: string, depth: number?): boolean
	depth = depth or 0
	if type(n) ~= "table" or (depth :: number) > 16 then
		return false
	end
	if n.type == "ref" and n.children == nil then
		return self:counts(self:target(n), k, (depth :: number) + 1)
	end
	for _, c in list(n.children) do
		if type(c) == "table" and c.enabled ~= false and c.layoutPosition ~= "absolute" then
			local raw = c[k]
			if raw == nil and c.type == "ref" then
				raw = (self:eff(c))[k]
			end
			if not (type(raw) == "string" and string.sub(raw, 1, 14) == "fill_container") then
				return true
			end
		end
	end
	return false
end

-- A file size as Vu draws it at a place: the fallback in parentheses where
-- the reference editor uses it (fill_container outside a layout, fit_content with nothing to
-- fit), else the sizing without it. `flow`/`kids` nil: not known.
local function sized(raw: any, flow: boolean?, kids: boolean?): any
	local v, lossy = sizing_in(raw)
	if not lossy then
		return v
	end
	local fb = fallback_of(raw)
	if fb ~= nil and ((v == "fill_container" and flow == false) or (v == "fit_content" and kids == false)) then
		return fb
	end
	return v
end

-- Whether a reusable the file format node needs a frame around it to be a Vu Component.
local function wraps(n: any): boolean
	if type(n) ~= "table" or not n.reusable then
		return false
	end
	local t = n.type
	if t == "frame" or t == "group" or t == "variants" then
		return false
	end
	if t == "ref" and n.children ~= nil then
		return false
	end
	return true
end

function Imp:members(v: any): { any }
	local out = {}
	local function walk(l)
		for _, c in list(l) do
			if type(c) == "table" then
				if c.reusable then
					table.insert(out, c)
				else
					walk(c.children)
				end
			end
		end
	end
	walk(v.children)
	return out
end

-- The variant a ref to `v` (a variants node) picks.
function Imp:pick(v: any, want: any, id: any): any
	local axes = if type(v.reusable) == "table" then v.reusable else {}
	local ms = self:members(v)
	for _, m in ms do
		local mv = if type(m.reusable) == "table" then m.reusable else {}
		local ok = true
		for axis, values in axes do
			local w = if type(want) == "table" and want[axis] ~= nil then want[axis] else (if type(values) == "table" then values[1] else nil)
			if mv[axis] ~= nil and mv[axis] ~= w then
				ok = false
				break
			end
		end
		if ok then
			return m
		end
	end
	if ms[1] then
		self.W.add("variant", "no variant matches a ref's choice; it shows the first", id)
	end
	return ms[1]
end

-- The the file format node a ref shows (a variants node's chosen member).
function Imp:target(ref: any): any
	local t = self.by_id[ref.ref]
	if type(t) == "table" and t.type == "variants" then
		return self:pick(t, ref.variant, ref.id)
	end
	return t
end

local STRUCT = { id = true, type = true, children = true, descendants = true, ref = true, variant = true, reusable = true }

-- A ref chain's root as plain the file format props (and the type at its base).
function Imp:eff(n: any, depth: number?): (any, string)
	depth = depth or 0
	if type(n) ~= "table" or depth > 16 then
		return {}, "frame"
	end
	if n.type == "ref" then
		local p, t = self:eff(self:target(n), depth + 1)
		for k, v in n do
			if not STRUCT[k] then
				p[k] = copy(v)
			end
		end
		return p, t
	end
	local p = {}
	for k, v in n do
		if not STRUCT[k] then
			p[k] = copy(v)
		end
	end
	return p, (if n.type == "variants" then "frame" else n.type)
end

-- Inner ids from a ref's root down to the drawn base (wrapped Components).
function Imp:chain(n: any, depth: number?): { string }
	local out = {}
	depth = depth or 0
	local cur = n
	while type(cur) == "table" and depth < 16 do
		local inner = self.inner[cur]
		if not inner then
			break
		end
		table.insert(out, inner)
		if cur.type ~= "ref" or cur.children ~= nil then
			break
		end
		cur = self:target(cur)
		depth += 1
	end
	return out
end

local function find_in(n: any, id: string): any
	for _, c in list(n and n.children) do
		if type(c) == "table" then
			if c.id == id then
				return c
			end
			local f = find_in(c, id)
			if f then
				return f
			end
		end
	end
	return nil
end

-- Inner ids from a file node down to what draws its content (wrapped
-- Components on the way).
function Imp:below(n: any): { string }
	if type(n) ~= "table" then
		return {}
	end
	if self.inner[n] then
		return self:chain(n)
	end
	if n.type == "ref" and n.children == nil then
		return self:chain(self:target(n))
	end
	return {}
end

local function append(a: { string }, b: { string }): { string }
	local out = table.clone(a)
	for _, x in b do
		table.insert(out, x)
	end
	return out
end

-- A descendants key under the ref `ref` as Vu's key; the file format node it names
-- (nil when not found); the inner ids to reach its own drawn root. A step
-- may name a node made by a replacement in a Component on the way (the file format
-- lets refs further down override it; Vu names it `<replaced>/<id>`).
function Imp:path(ref: any, key: string, depth: number?): (string, any, { string })
	depth = depth or 0
	local x, at = ref, {}
	local found = nil
	local parts = split(key, "/")
	for i, s in parts do
		-- the ref levels below x: { node, Vu path to what holds its overrides }
		local levels = {}
		local r, pre, d = x, at, 0
		while type(r) == "table" and d < 16 do
			if self.inner[r] and r ~= ref then
				pre = append(pre, { self.inner[r] })
			end
			if r.type ~= "ref" or r.children ~= nil then
				break
			end
			table.insert(levels, { node = r, pre = pre })
			r = self:target(r)
			d += 1
		end
		found = find_in(r, s)
		if found then
			at = append(pre, { self.vid[found] or s })
		elseif depth < 8 then
			for _, lv in levels do
				local rn = lv.node
				if rn ~= ref and type(rn.descendants) == "table" then
					for _, k in sorted_keys(rn.descendants) do
						local v = rn.descendants[k]
						if type(v) == "table" then
							-- a replacement keeps the replaced node's id in Vu;
							-- what it holds is named under it
							local f, own = nil, false
							if v.type ~= nil and v.id == s then
								f, own = v, true
							elseif type(v.children) == "table" then
								f = find_in(v, s)
							end
							if f then
								local vk = self:path(rn, k, depth + 1)
								found = f
								at = append(lv.pre, split(vk, "/"))
								if not own then
									table.insert(at, s)
								end
								break
							end
						end
					end
				end
				if found then
					break
				end
			end
		end
		if not found then
			local segs = table.clone(at)
			for _, inner in self:below(x) do
				table.insert(segs, inner)
			end
			for j = i, #parts do
				table.insert(segs, parts[j])
			end
			return table.concat(segs, "/"), nil, {}
		end
		x = found
	end
	return table.concat(at, "/"), found, self:below(found)
end

-- Keys of a node or an override, as Vu's (in place on `out`). `base`: the
-- the file format props the override's target has. Returns stroke/icon/size originals
-- to keep when `node` (a whole node, not an override). `src`: the file format node
-- `out` was made from, for sizes that depend on where it is.
function Imp:props(out: any, base: any?, node: boolean, id: any, src: any?)
	-- metadata.vu: what Vu had there
	local md = out.metadata
	if type(md) == "table" and type(md.vu) == "table" then
		for k, v in md.vu do
			out[k] = copy(v)
		end
		md = copy(md)
		md.vu = nil
		if md.type == "zeron" and next(md, nil) ~= nil then
			local only = true
			for k in md do
				if k ~= "type" then
					only = false
				end
			end
			if only then
				md = nil
			end
		end
		out.metadata = md
	end
	local lp = out.layoutPosition
	if lp ~= nil then
		out.layoutPosition = nil
		if lp == "absolute" then
			out.absolute = true
		elseif node then
			self:keep(out, "absolute", nil, { layoutPosition = lp })
		end
	end
	if out.placeholder ~= nil then
		local ph = out.placeholder
		out.placeholder = nil
		if ph == true then
			out.inProgress = true
		elseif node then
			self:keep(out, "inProgress", nil, { placeholder = ph })
		end
	end
	for _, k in { "width", "height" } do
		local orig = out[k]
		local v, lossy = sizing_in(orig)
		if lossy then
			if src ~= nil then
				local flow = self:flows(src)
				local kids = nil
				if v == "fit_content" then
					kids = self:counts(src, k)
				end
				v = sized(orig, flow, kids)
			end
			out[k] = v
			if node then
				self:keep(out, k, v, { [k] = orig })
			end
		end
	end
	-- a path without a viewBox: the file format fits its geometry's bounds to the box
	if type(out.geometry) == "string" and out.viewBox == nil and (node or (base and base.viewBox == nil and base.geometry ~= nil)) and (not node or out.type == "path") then
		local vb = tight_view_box(out.geometry)
		if vb then
			out.viewBox = vb
			if node then
				self:keep(out, "viewBox", vb, {})
			end
		end
	end
	if has_stroke(out) then
		local orig = {}
		for _, k in STROKE_KEYS do
			orig[k] = out[k]
		end
		local s, changed = stroke_in(out, base)
		for _, k in STROKE_KEYS do
			out[k] = nil
		end
		if s ~= nil and (not empty(s) or orig.stroke ~= nil) then
			if type(s) == "table" and s.fill ~= nil then
				s.fill = fills_in(s.fill, self, id)
			end
			out.stroke = s
		end
		if changed then
			self.stroke_fills = true
			if node then
				self:keep(out, "stroke", out.stroke, orig)
			end
		else
			self.stroke_object = true
		end
	end
	if out.fill ~= nil then
		out.fill = fills_in(out.fill, self, id)
	end
	local e = out.effect
	if type(e) == "table" then
		for _, x in list(e) do
			if type(x) == "table" and x.type == "shader" then
				self.W.add("shader-effect", "shader effect kept inert", id)
			end
		end
	end
	-- icons: library + icon (icon_font: iconFontFamily + iconFontName)
	if out.iconFontName ~= nil or out.iconFontFamily ~= nil or out.library ~= nil or (out.icon ~= nil and (node or (base and (base.library ~= nil or base.iconFontFamily ~= nil or base.type == "icon" or base.type == "icon_font")))) then
		local orig = { icon = out.icon, library = out.library, iconFontFamily = out.iconFontFamily, iconFontName = out.iconFontName }
		local lib = out.library or out.iconFontFamily or (base and (base.library or base.iconFontFamily))
		local name = out.icon or out.iconFontName or (base and (base.icon or base.iconFontName))
		local full, why = icon_in(lib, name)
		if why then
			self.W.add("icon:" .. why, why, id)
		end
		out.library, out.iconFontFamily, out.iconFontName = nil, nil, nil
		out.icon = full
		local blib, bname = icon_out(full)
		local same = full ~= nil and bname == (orig.icon or orig.iconFontName) and blib == (orig.library or orig.iconFontFamily)
		if node and not same then
			self:keep(out, "icon", full, orig)
		elseif not node and full == nil then
			-- an override Vu can't show: keep it as it was
			for k, v in orig do
				out[k] = v
			end
		end
	end
end

-- A file node as a Vu node (nil to leave out). `vset`: the variants node
-- whose members are below; `detached`: inside a ref's descendants (ids
-- there aren't the doc's).
function Imp:node(n: any, path: string, vset: any?, detached: boolean?): any
	if type(n) ~= "table" then
		self.W.add("bad-node", "a child that isn't a node was left out")
		return nil
	end
	local t = n.type
	if type(t) ~= "string" then
		self.W.add("no-type", "a node without a type was left out", n.id)
		return nil
	end
	local vid = self.vid[n]
	if vid == nil then
		vid = if valid_id(n.id) then n.id else self:gen("d" .. path)
	end
	if wraps(n) and not detached then
		return self:wrapped(n, vid, path, vset)
	end
	if t == "ref" then
		if n.children ~= nil then
			return self:inline(n, vid, path, vset, detached)
		end
		return self:instance(n, vid, path, detached)
	end
	if not SAME[t] and t ~= "group" and t ~= "variants" and t ~= "icon_font" and t ~= "line" then
		return self:placeholder(n, vid, path)
	end
	local out = {}
	for k, v in n do
		if k ~= "children" then
			out[k] = copy(v)
		end
	end
	out.id = vid
	if n.id ~= vid and n.id ~= nil then
		self:stash(out).id = n.id
	end
	self:props(out, nil, true, vid, n)
	-- the file format sizes a text only with a textGrowth: without one it grows to fit
	if t == "text" and n.textGrowth == nil and (n.width ~= nil or n.height ~= nil) then
		out.textGrowth = "auto"
		self:keep(out, "textGrowth", "auto", {})
	end
	-- reusable: true, or a variants member's axis values
	if type(n.reusable) == "table" then
		out.reusable = true
		self:stash(out).reusable = copy(n.reusable)
		if vset then
			local props = {}
			for k, v in n.reusable do
				if type(k) == "string" and (type(v) == "string" or type(v) == "number" or type(v) == "boolean") then
					props[k] = tostring(v)
				end
			end
			if next(props) == nil then
				props.Variant = tostring(n.name or vid)
			end
			out.variant = { set = vset.set, props = props }
		end
	elseif n.reusable == false then
		out.reusable = nil
		self:stash(out).reusable = false
	end
	if t == "frame" or t == "variants" then
		if out.layout == nil then
			out.layout = "horizontal"
			self:stash(out).flow = true
		end
	end
	if t == "variants" then
		out.type = "frame"
		local st = self:stash(out)
		st.type = "variants"
		st.axes = copy(n.reusable)
		out.reusable = nil
		st.reusable = nil
		local name = if type(n.name) == "string" and n.name ~= "" then n.name else vid
		if self.sets[name] then
			name = name .. " (" .. vid .. ")"
		end
		self.sets[name] = true
		vset = { set = name }
	elseif t == "group" then
		out.type = "frame"
		out.layout = "none"
		self:stash(out).type = "group"
	elseif t == "icon_font" then
		out.type = "icon"
		self:stash(out).type = "icon_font"
	elseif t == "line" then
		out.type = "path"
		out.geometry = "M0 0L1 1"
		out.viewBox = { 0, 0, 1, 1 }
		local st = self:stash(out)
		st.type = "line"
		self:keep(out, "geometry", out.geometry, {})
		self:keep(out, "viewBox", out.viewBox, {})
	end
	if n.children ~= nil then
		local kids = {}
		for i, c in list(n.children) do
			local member_scope = vset
			if t ~= "variants" and out.reusable then
				member_scope = nil
			end
			local k = self:node(c, path .. "." .. (i - 1), member_scope, detached)
			if k then
				table.insert(kids, k)
			end
		end
		out.children = kids
	end
	return out
end

-- A reusable node Vu can't make a Component of (a ref, a shape, a text):
-- a frame Component holding it.
function Imp:wrapped(n: any, vid: string, path: string, vset: any?): any
	local inner_src = copy(n)
	inner_src.reusable = nil
	local inner_id = self.inner[n]
	self.vid[inner_src] = inner_id
	local inner = self:node(inner_src, path, nil, false)
	if inner == nil then
		return nil
	end
	inner.id = inner_id
	if inner[M.STASH] then
		inner[M.STASH].id = nil
		if next(inner[M.STASH]) == nil then
			inner[M.STASH] = nil
		end
	end
	local w: any = { id = vid, type = "frame", name = n.name, layout = "vertical", reusable = true, children = { inner } }
	local st = self:stash(w)
	st.wrap = inner_id
	if n.id ~= vid and n.id ~= nil then
		st.id = n.id
	end
	if type(n.reusable) == "table" then
		st.reusable = copy(n.reusable)
		if vset then
			local props = {}
			for k, v in n.reusable do
				props[k] = tostring(v)
			end
			if next(props) == nil then
				props.Variant = tostring(n.name or vid)
			end
			w.variant = { set = vset.set, props = props }
		end
	end
	for k in COMMON do
		if k ~= "id" and k ~= "name" and inner[k] ~= nil then
			w[k] = inner[k]
			inner[k] = nil
		end
	end
	-- a filling Component fills through its frame (outside a layout, its
	-- frame takes the format's fallback size)
	local p = self:eff(n)
	local flow = self:flows(n)
	for _, k in { "width", "height" } do
		local v = sizing_in(p[k])
		if type(v) == "string" and string.sub(v, 1, 14) == "fill_container" then
			local at = sized(p[k], flow, nil)
			w[k] = at
			if type(at) == "number" then
				st.fb = st.fb or {}
				st.fb[k] = at
			end
			if inner[k] ~= nil or type(at) ~= "number" then
				inner[k] = "fill_container"
			end
		end
	end
	return w
end

-- A ref Vu draws as an Instance.
function Imp:instance(n: any, vid: string, path: string, detached: boolean?): any
	local out: any = { id = vid, type = "instance" }
	local st = {}
	if n.id ~= vid and n.id ~= nil then
		st.id = n.id
	end
	local tgt = self:target(n)
	local raw = self.by_id[n.ref]
	if tgt == nil then
		self.W.add("ref", "a ref names a Component the document doesn't have", vid)
		out.ref = n.ref
	else
		out.ref = self.vid[tgt] or tgt.id
	end
	if type(raw) == "table" and raw.type == "variants" then
		st.vref = { ref = n.ref, variant = copy(n.variant), w = out.ref }
	elseif n.variant ~= nil then
		st.variant = copy(n.variant)
	end
	if n.reusable == false then
		st.reusable = false
	end
	local base_props = if tgt then (self:eff(tgt)) else {}
	-- root overrides
	local own = {}
	for k, v in n do
		if not STRUCT[k] then
			own[k] = copy(v)
		end
	end
	self:props(own, base_props, true, vid, n)
	local tchain = if tgt then self:chain(tgt) else {}
	local desc = {}
	local dstash = {}
	local routed = nil
	for k, v in own do
		if k == M.STASH then
			for sk, sv in v do
				st[sk] = sv
			end
		elseif #tchain > 0 and not COMMON[k] and not VU_ONLY[k] and k ~= "metadata" then
			routed = routed or {}
			routed[k] = v
		else
			out[k] = v
		end
	end
	if routed then
		-- a wrapped Component: its drawn root is inside
		for _, k in { "width", "height" } do
			local v = routed[k]
			if v ~= nil then
				if v == "fill_container" then
					out[k] = "fill_container"
				else
					out[k] = "fit_content"
				end
			end
		end
		desc[table.concat(tchain, "/")] = routed
	end
	-- a size the Instance takes from its Component: the format's applies at the
	-- Instance's place (the fallback outside a layout, filling inside one)
	if tgt then
		local flow, tflow = self:flows(n), self:flows(tgt)
		for _, k in { "width", "height" } do
			local braw = base_props[k]
			if own[k] == nil and flow ~= nil and fallback_of(braw) ~= nil then
				local fit = sizing_in(braw) == "fit_content" and #tchain == 0
				local want = sized(braw, flow, if fit then self:counts(n, k) else nil)
				local has = sized(braw, tflow, if fit then self:counts(tgt, k) else nil)
				if want ~= has then
					out[k] = want
					st.keep = st.keep or {}
					st.keep[k] = { w = want, p = {} }
				end
			end
		end
	end
	-- descendants
	local src = n.descendants
	if type(src) == "table" then
		for _, key in sorted_keys(src) do
			local val = src[key]
			local vkey, found, tail = self:path(n, key)
			local before = {}
			local v2
			if type(val) ~= "table" then
				self.W.add("override", "an override that isn't an object was kept as it was", vid)
				v2 = val
			elseif val.type ~= nil then
				v2 = self:node(val, path .. ":" .. key, nil, true)
			elseif val.children ~= nil and found then
				-- a children override: the node, replaced
				local merged = copy(found)
				for pk, pv in val do
					merged[pk] = copy(pv)
				end
				merged.reusable = nil
				v2 = self:node(merged, path .. ":" .. key, nil, true)
			else
				local fp = if found then (self:eff(found)) else nil
				local o = copy(val)
				self:props(o, fp, false, vid)
				o[M.STASH] = nil
				if #tail > 0 then
					local common, rest = {}, {}
					for pk, pv in o do
						if COMMON[pk] then
							common[pk] = pv
						else
							rest[pk] = pv
						end
					end
					if next(common) then
						desc[vkey] = common
						before[vkey] = common
					end
					if next(rest) then
						local rk = vkey .. "/" .. table.concat(tail, "/")
						desc[rk] = rest
						before[rk] = rest
					end
					v2 = nil
				else
					v2 = o
				end
			end
			if v2 ~= nil then
				if desc[vkey] ~= nil and type(desc[vkey]) == "table" and type(v2) == "table" and v2.type == nil then
					for pk, pv in v2 do
						desc[vkey][pk] = pv
					end
				else
					desc[vkey] = v2
				end
				before[vkey] = v2
			end
			if found == nil and val ~= nil and type(val) == "table" and val.type == nil and self:target(n) then
				self.W.add("override-miss", "an override names a node its Component doesn't have; kept for the file format", vid)
			end
			local nb = 0
			for _ in before do
				nb += 1
			end
			local back = {}
			for _, sg in split(vkey, "/") do
				if not self.inner_ids[sg] then
					table.insert(back, self.design_file_of[sg] or sg)
				end
			end
			if table.concat(back, "/") ~= key or nb ~= 1 or not equal(before[vkey], val) then
				local w = {}
				for bk, bv in before do
					w[bk] = if type(bv) == "table" then print_hash(bv) else bv
				end
				dstash[key] = { v = copy(val), w = w }
			end
		end
	end
	if next(desc) ~= nil then
		out.descendants = desc
	end
	if next(dstash) ~= nil then
		st.desc = dstash
	end
	if routed then
		st.routed = true
	end
	if next(st) ~= nil then
		out[M.STASH] = st
	end
	return out
end

-- A ref with its own children (filling a slot): Vu draws it as a frame
-- with the Component's root properties; written back as the ref.
function Imp:inline(n: any, vid: string, path: string, vset: any?, detached: boolean?): any
	local tgt = self:target(n)
	local p, base_type = self:eff(tgt)
	local merged = {}
	for k, v in p do
		merged[k] = v
	end
	for k, v in n do
		if not STRUCT[k] then
			merged[k] = copy(v)
		end
	end
	merged.type = if base_type == "group" then "group" else "frame"
	merged.id = n.id
	merged.children = n.children
	merged.reusable = n.reusable
	self.vid[merged] = vid
	self.parent_of[merged] = self.parent_of[n]
	local out = self:node(merged, path, vset, detached)
	if out == nil then
		return nil
	end
	local st = self:stash(out)
	local own = {}
	for k in n do
		if not STRUCT[k] then
			table.insert(own, k)
		end
	end
	table.sort(own)
	st.inline = { ref = n.ref, variant = copy(n.variant), own = own, base = p, desc = copy(n.descendants) }
	if n.descendants ~= nil then
		self.W.add("inline-desc", "a ref with its own children also has overrides; they're kept for the file format only", vid)
	end
	return out
end

-- A node Vu has no form for (note, prompt, script, browser, …): a frame of
-- its size drawn with native layers that say what it is, the node kept
-- whole for the file format. A note's and a prompt's text stay editable and go back to
-- the file format; the rest is only shown. Nothing is fetched or run.
local MONO = "Geist Mono"

function Imp:made(path: string, key: string, t: any): any
	local id = self:gen(path .. "/" .. key)
	self.used[id] = true
	t.id = id
	t.name = t.name or key
	return t
end

function Imp:caption(path: string, key: string, content: string, extra: any?): any
	local t: any = { type = "text", content = content, fontSize = 12, fill = "#6B7280", textGrowth = "fixed-width", width = "fill_container" }
	for k, v in (extra or {}) do
		t[k] = v
	end
	return self:made(path, key, t)
end

-- A row with an icon and a label.
function Imp:heading(path: string, icon: string, label: string, color: string, extra: { any }?): any
	local kids = {
		self:made(path, "icon", { type = "icon", icon = icon, width = 14, height = 14, fill = color }),
		self:made(path, "label", { type = "text", content = label, fontSize = 12, fontWeight = "600", fill = color }),
	}
	for _, k in (extra or {}) do
		table.insert(kids, k)
	end
	return self:made(path, "header", { type = "frame", layout = "horizontal", gap = 6, alignItems = "center", width = "fill_container", children = kids })
end

local function short(v: any, max: number): string
	local s = if type(v) == "string" then v else (if v == nil then "" else tostring(v))
	s = string.gsub(s, "[%c]", " ")
	if utf8.len(s) and (utf8.len(s) :: number) > max then
		local cut = utf8.offset(s, max)
		s = string.sub(s, 1, (cut or (max + 1)) - 1) .. "…"
	end
	return s
end

local function host_of(url: any): string
	if type(url) ~= "string" or url == "" then
		return "No address"
	end
	return string.match(url, "^%a[%w+.-]*://([^/?#]+)") or short(url, 60)
end

function Imp:placeholder(n: any, vid: string, path: string): any
	local t = n.type
	local out: any = { id = vid, type = "frame", name = n.name or t, layout = "none" }
	for _, k in { "x", "y", "width", "height", "enabled", "opacity", "rotation", "flipX", "flipY", "theme", "layoutPosition", "clip", "cornerRadius", "effect", "stroke", "strokeWidth", "strokeAlignment", "strokeLinecap", "strokeLinejoin", "strokeDash", "metadata" } do
		if n[k] ~= nil then
			out[k] = copy(n[k])
		end
	end
	self:props(out, nil, true, vid, n)
	local keep = copy(n)
	keep.id = nil
	local st = self:stash(out)
	st.node = keep
	if n.id ~= vid and n.id ~= nil then
		st.id = n.id
	end
	local p = path
	if t == "note" then
		out.fill = if type(n.color) == "string" then n.color else "#FEE484"
		out.layout = "vertical"
		out.padding = 12
		out.cornerRadius = out.cornerRadius or 4
		out.clip = if out.clip == nil then true else out.clip
		local tid = self:gen(p .. "/text")
		self.used[tid] = true
		out.children = { { id = tid, type = "text", name = "content", content = if type(n.content) == "string" then n.content else "", fill = "#1F2937", fontSize = 14, lineHeight = 1.4, textGrowth = "fixed-width", width = "fill_container" } }
		self.W.add("note", "note drawn as a colored frame with its text (editable, written back)", vid)
	elseif t == "prompt" then
		-- an AI prompt the file format runs on request: shown as a card with its text,
		-- which can be edited and goes back to the file format; never sent anywhere
		out.fill = "#FFFFFF"
		out.cornerRadius = out.cornerRadius or 12
		out.stroke = out.stroke or { fill = "#8B5CF6", thickness = 1, align = "inside" }
		out.layout, out.padding, out.gap = "vertical", 16, 10
		out.clip = if out.clip == nil then true else out.clip
		local extra = {}
		if type(n.model) == "string" and n.model ~= "" then
			table.insert(extra, self:made(p, "model", { type = "text", content = n.model, fontSize = 12, fill = "#6B7280" }))
		end
		out.children = {
			self:heading(p, "lucide:bot", "Prompt", "#7C3AED", extra),
			self:made(p, "content", { type = "text", content = if type(n.content) == "string" then n.content else "", fontSize = 14, lineHeight = 1.5, fill = "#111827", textGrowth = "fixed-width", width = "fill_container" }),
		}
		self.W.add("prompt", "prompt shown as a card with its text (editable, written back; not run)", vid)
	elseif t == "script" then
		local img = call(self.opts.script, n.scriptUri, copy(n))
		local ok, preview = false, nil
		if self.opts.preview then ok, preview = pcall(self.opts.preview, n.scriptUri, n) end
		if ok and type(preview) == "table" then
			out.children = {}
			for i, child in preview do
				table.insert(out.children, self:made(p, "preview-" .. i, child))
			end
			return out
		end
		out.cornerRadius = out.cornerRadius or 8
		out.clip = if out.clip == nil then true else out.clip
		if img then
			out.fill = { type = "image", url = img, mode = "cover" }
		else
			out.fill = "#F8FAFC"
			out.stroke = out.stroke or { fill = "#94A3B8", thickness = 1, align = "inside", dashPattern = { 4, 4 } }
			out.layout, out.padding, out.gap = "vertical", 12, 6
			local kids = { self:heading(p, "lucide:file-code", "Script", "#475569") }
			table.insert(kids, self:caption(p, "uri", if type(n.scriptUri) == "string" and n.scriptUri ~= "" then short(n.scriptUri, 120) else "No script file", { fontFamily = MONO, fill = "#334155" }))
			if type(n.inputs) == "table" then
				local keys = sorted_keys(n.inputs)
				for i, k in keys do
					if i > 8 then
						table.insert(kids, self:caption(p, "more", `{#keys - 8} more inputs`, { fontSize = 11 }))
						break
					end
					table.insert(kids, self:caption(p, "input" .. i, short(k, 40) .. ": " .. short(n.inputs[k], 80), { fontFamily = MONO, fontSize = 11 }))
				end
			end
			table.insert(kids, self:caption(p, "status", "Not run", { fontSize = 11, fill = "#94A3B8" }))
			out.children = kids
		end
		self.W.add("script", "script node kept inert (not run)", vid)
	elseif t == "browser" then
		-- a live web page in the file format: its address, never loaded
		out.fill = "#FFFFFF"
		out.cornerRadius = out.cornerRadius or 8
		out.clip = true
		out.stroke = out.stroke or { fill = "#D1D5DB", thickness = 1, align = "inside" }
		out.layout = "vertical"
		local dots = {}
		for i, c in { "#F87171", "#FBBF24", "#34D399" } do
			table.insert(dots, self:made(p, "dot" .. i, { type = "ellipse", width = 8, height = 8, fill = c }))
		end
		table.insert(dots, self:caption(p, "url", if type(n.url) == "string" and n.url ~= "" then short(n.url, 200) else "No address", { fontSize = 11 }))
		local bar = self:made(p, "bar", { type = "frame", layout = "horizontal", gap = 6, alignItems = "center", padding = { 0, 12 }, width = "fill_container", height = 32, fill = "#F3F4F6", children = dots })
		local body = {
			self:made(p, "globe", { type = "icon", icon = "lucide:globe", width = 24, height = 24, fill = "#9CA3AF" }),
			self:made(p, "host", { type = "text", content = host_of(n.url), fontSize = 14, fontWeight = "600", fill = "#374151" }),
		}
		if type(n.deviceId) == "string" then
			table.insert(body, self:made(p, "device", { type = "text", content = short(n.deviceId, 60), fontSize = 12, fill = "#6B7280" }))
		end
		table.insert(body, self:made(p, "status", { type = "text", content = "Live page not loaded", fontSize = 12, fill = "#9CA3AF" }))
		out.children = { bar, self:made(p, "page", { type = "frame", layout = "vertical", gap = 6, alignItems = "center", justifyContent = "center", width = "fill_container", height = "fill_container", children = body }) }
		self.W.add("browser", "browser node shown with its address (the page isn't loaded)", vid)
	else
		out.fill = out.fill or "#F9FAFB"
		out.stroke = out.stroke or { fill = "#9CA3AF", thickness = 1, align = "inside", dashPattern = { 4, 4 } }
		out.layout, out.padding, out.gap = "vertical", 8, 4
		out.cornerRadius = out.cornerRadius or 6
		local kids = { self:made(p, "kind", { type = "text", content = short(t, 40), fontSize = 12, fontWeight = "600", fill = "#4B5563" }) }
		if type(n.content) == "string" and n.content ~= "" then
			table.insert(kids, self:caption(p, "content", short(n.content, 400)))
		end
		out.children = kids
		self.W.add("type:" .. t, `"{t}" node kept for the file format, shown as a labelled frame`, vid)
	end
	return out
end

local function name_ok(name: string): boolean
	return string.match(name, "^[%w%-_%./]+$") ~= nil
end

-- Variables as Tokens: aliases ("$other") resolved per theme, names Vu
-- can't refer to renamed.
function Imp:tokens(vars: any, themes: any): (any, any, any)
	local renames, back = {}, {}
	local taken = {}
	for name in vars do
		if type(name) == "string" and name_ok(name) then
			taken[name] = true
		end
	end
	for _, name in sorted_keys(vars) do
		if not name_ok(name) then
			local base = string.gsub(name, "[^%w%-_%./]", "-")
			if base == "" then
				base = "var"
			end
			local v, i = base, 1
			while taken[v] do
				i += 1
				v = base .. "-" .. i
			end
			taken[v] = true
			renames[name] = v
			back[v] = name
			self.W.add("var-name", "a variable's name had characters Vu can't refer to; renamed (kept for the file format)", name)
		end
	end
	self.renames = renames
	local default = {}
	for axis, values in (themes or {}) do
		if type(values) == "table" and values[1] ~= nil then
			default[axis] = values[1]
		end
	end
	local function read(name: string, theme: any, depth: number): any
		local def = vars[name]
		if type(def) ~= "table" then
			return nil
		end
		local v = def.value
		if type(v) == "table" then
			local best, best_n = nil, -1
			for _, c in v do
				if type(c) == "table" then
					local ok, n = true, 0
					for axis, val in (if type(c.theme) == "table" then c.theme else {}) do
						n += 1
						if theme[axis] ~= val then
							ok = false
						end
					end
					if ok and n > best_n then
						best, best_n = c, n
					end
				end
			end
			v = if best then best.value else (if type(v[1]) == "table" then v[1].value else nil)
		end
		if type(v) == "string" and string.sub(v, 1, 1) == "$" and depth < 16 then
			local r = read(string.sub(v, 2), theme, depth + 1)
			if r ~= nil then
				return r
			end
		end
		return v
	end
	-- the mode axes a variable's value depends on, through its aliases
	local function axes_of(start: string): { [string]: boolean }
		local out, seen = {}, {}
		local function go(nm: string, depth: number)
			if depth > 16 or seen[nm] then
				return
			end
			seen[nm] = true
			local def = vars[nm]
			if type(def) ~= "table" then
				return
			end
			local cands = if type(def.value) == "table" then def.value else { { value = def.value } }
			for _, c in cands do
				if type(c) == "table" then
					for a in (if type(c.theme) == "table" then c.theme else {}) do
						out[a] = true
					end
					if type(c.value) == "string" and string.sub(c.value, 1, 1) == "$" then
						go(string.sub(c.value, 2), depth + 1)
					end
				end
			end
		end
		go(start, 0)
		return out
	end
	local out, kept = {}, {}
	for _, name in sorted_keys(vars) do
		local def = vars[name]
		local vname = renames[name] or name
		if type(def) ~= "table" or (def.type ~= "color" and def.type ~= "number" and def.type ~= "string" and def.type ~= "boolean") then
			self.W.add("var-type", "a variable of a type Vu doesn't have was kept for the file format only", name)
			kept[vname] = { v = copy(def), n = name, skip = true }
		else
			local tok = { type = def.type }
			local function one(value: any, theme: any): any
				local th = table.clone(default)
				for k, x in theme do
					th[k] = x
				end
				local r = read(string.sub(value, 2), th, 1)
				if r ~= nil and not (type(r) == "string" and string.sub(r, 1, 1) == "$") then
					return r
				end
				self.W.add("var-alias", "a variable refers to one that can't be resolved", name)
				return copy(value)
			end
			-- A value as Vu's candidates: an alias whose target changes with
			-- modes this value doesn't fix gets one candidate per mode.
			local function expand(value: any, theme: any): { any }
				if not (type(value) == "string" and string.sub(value, 1, 1) == "$") then
					return { { value = copy(value), theme = theme } }
				end
				local axes = {}
				for a in axes_of(string.sub(value, 2)) do
					if theme[a] == nil and type(themes) == "table" and type(themes[a]) == "table" and themes[a][1] ~= nil then
						table.insert(axes, a)
					end
				end
				table.sort(axes)
				local combos = { {} }
				for _, a in axes do
					local grown = {}
					for _, c in combos do
						for _, v in themes[a] do
							local cc = table.clone(c)
							cc[a] = v
							table.insert(grown, cc)
						end
					end
					combos = grown
					if #combos > 64 then
						self.W.add("var-modes", "an alias depends on too many modes; resolved in the default ones", name)
						combos = { {} }
						break
					end
				end
				local out = {}
				local first, same = nil, true
				for i, c in combos do
					local th = table.clone(theme)
					for k, x in c do
						th[k] = x
					end
					local r = one(value, th)
					if i == 1 then
						first = r
					elseif not equal(first, r) then
						same = false
					end
					table.insert(out, { value = r, theme = th })
				end
				if same then
					return { { value = first, theme = theme } }
				end
				return out
			end
			if type(def.value) == "table" then
				local vals = {}
				for _, c in def.value do
					if type(c) == "table" then
						local th = if type(c.theme) == "table" then copy(c.theme) else {}
						for _, e in expand(c.value, th) do
							table.insert(vals, e)
						end
					end
				end
				tok.value = vals
			else
				local e = expand(def.value, {})
				if #e == 1 and empty(e[1].theme) then
					tok.value = e[1].value
				else
					tok.value = e
				end
			end
			out[vname] = tok
			local norm = copy(tok)
			if type(norm.value) == "table" then
				for _, c in norm.value do
					if type(c) == "table" and empty(c.theme) then
						c.theme = nil
					end
				end
			end
			if vname ~= name or not equal(norm, def) then
				kept[vname] = { v = copy(def), w = copy(tok), n = name }
			end
		end
	end
	return out, kept, back
end

-- "$name" references renamed, everywhere in a value.
local function rename_refs(v: any, map: any): any
	if type(v) == "string" then
		if string.sub(v, 1, 1) == "$" then
			local r = map[string.sub(v, 2)]
			if r then
				return "$" .. r
			end
		end
		return v
	elseif type(v) == "table" then
		for k, x in v do
			if k ~= M.STASH then
				v[k] = rename_refs(x, map)
			end
		end
	end
	return v
end

function M.fromDesignFile(doc: any, opts: any?): (any?, { string })
	opts = opts or {}
	local W = warner()
	if type(doc) == "string" then
		if type(opts.decode) ~= "function" then
			return nil, { "the document is text: pass opts.decode, or decode it first" }
		end
		local ok, d = pcall(opts.decode, doc)
		if not ok or type(d) ~= "table" then
			return nil, { "that isn't JSON" }
		end
		doc = d
	end
	if type(doc) ~= "table" then
		return nil, { "a design file is an object or a list of nodes" }
	end
	if is_zdesign(doc) then
		local d = copy(doc)
		d.children = list(d.children)
		d.version = d.version or "1.0"
		return d, {}
	end
	local self = setmetatable({ opts = opts, W = W, used = {}, vid = {}, by_id = {}, design_file_of = {}, parent_of = {}, inner = {}, inner_ids = {}, sets = {}, renames = {} }, Imp)
	local form, roots, pages, all = "classic", nil, nil, nil
	local stash: any = {}
	if is_list(doc) then
		form, roots = "example", doc
	elseif type(doc.type) == "string" and doc.children == nil or (type(doc.type) == "string" and doc.type ~= "page" and doc.version == nil) then
		form, roots = "example", { doc }
	else
		if doc.children ~= nil and type(doc.children) ~= "table" then
			return nil, { "a document's children are a list" }
		end
		roots = list(doc.children)
		for _, c in roots do
			if type(c) == "table" and c.type == "page" then
				form = "pages"
				break
			end
		end
		stash.version = doc.version
		stash.imports = copy(doc.imports)
		if doc.imports ~= nil and not empty(doc.imports) then
			W.add("imports", "imported design file files aren't loaded; their components and variables are missing")
		end
		local extra = nil
		for k, v in doc do
			if not DOC_KEYS[k] and k ~= "zeron" then
				extra = extra or {}
				extra[k] = copy(v)
			end
		end
		stash.extra = extra
	end
	stash.form = form
	-- pages: their nodes, side by side as Vu has one Canvas
	local page_of = {}
	if form == "pages" then
		pages = {}
		local flat = {}
		all = {}
		local want = opts.page
		for i, pg in roots do
			if type(pg) == "table" then
				local info = {}
				for k, v in pg do
					if k ~= "children" then
						info[k] = copy(v)
					end
				end
				table.insert(pages, info)
				local pick = want == nil or want == pg.id or want == pg.name or want == i
				for _, c in list(pg.children) do
					table.insert(all, c)
				end
				if pick then
					for _, c in list(pg.children) do
						table.insert(flat, c)
						if type(c) == "table" then
							page_of[c] = pg.id
						end
					end
				end
			end
		end
		stash.pages = pages
		-- (lane 02) Lab pages: doc.pages + root.page. A file page id the Lab
		-- can't use gets a plain one, kept as `lab` for the way back.
		local lab_pages, lab_of, seen = {}, {}, {}
		for i, info in pages do
			local pid = info.id
			if not Pages.valid_id(pid) or seen[pid] then
				local base = if type(pid) == "string" then string.gsub(pid, "[^%w_%-]", "-") else ""
				base = string.sub(base, 1, 48)
				if base == "" or not Pages.valid_id(base) then
					base = "page" .. i
				end
				pid = base
				local k = 2
				while seen[pid] or self.used[pid] do
					pid = base .. "-" .. k
					k += 1
				end
				info.lab = pid
			end
			seen[pid] = true
			if info.id ~= nil then
				lab_of[info.id] = pid
			end
			local pick = want == nil or want == info.id or want == info.name or want == i
			if pick then
				table.insert(lab_pages, { id = pid, name = Pages.clean_name(info.name) or `Page {i}` })
			end
		end
		for c, pgid in page_of do
			page_of[c] = lab_of[pgid] or pgid
		end
		stash.lab_pages = lab_pages
		roots = flat
	end
	for _, info in (pages or {}) do
		if valid_id(info.id) then
			self.used[info.id] = true
		end
	end
	self:assign(all or roots, "")
	-- wrapped Components' inner ids
	local function inners(l)
		for _, n in list(l) do
			if type(n) == "table" then
				if wraps(n) then
					local vid = self.vid[n] or "c"
					local id, k = vid .. "-in", 1
					while self:taken(id) do
						k += 1
						id = vid .. "-in" .. k
					end
					self.used[id] = true
					self.inner[n] = id
					self.inner_ids[id] = true
				end
				inners(n.children)
			end
		end
	end
	inners(roots)
	local vars = if type(doc.variables) == "table" and not is_list(doc) then doc.variables else {}
	local themes = if type(doc.themes) == "table" and not is_list(doc) then copy(doc.themes) else nil
	local tokens, kept, back = self:tokens(vars, themes)
	local out_roots = {}
	for i, n in roots do
		local v = self:node(n, tostring(i - 1), nil, false)
		if v then
			if page_of[n] ~= nil then
				v.page = page_of[n]
			end
			table.insert(out_roots, v)
		end
	end
	if next(self.renames) ~= nil then
		rename_refs(out_roots, self.renames)
		for _, tok in tokens do
			rename_refs(tok.value, self.renames)
		end
	end
	stash.stroke = if self.stroke_object then "object" elseif self.stroke_fills then "fills" else nil
	if next(kept) ~= nil then
		stash.vars = kept
	end
	if next(back) ~= nil then
		stash.renames = back
	end
	-- overrides the export gives back as they were need nothing kept
	do
		local ex = setmetatable({ opts = {}, W = warner(), to_design_file = {}, design_file_used = {}, inner_ids = {}, wrap_of = {} }, Exp)
		ex.stroke_form = stroke_form(stash, if form == "example" then "pages" else form)
		ex:scan(out_roots)
		local function walk(l)
			for _, n in list(l) do
				if type(n) == "table" then
					local st = n[M.STASH]
					if n.type == "instance" and type(st) == "table" and type(st.desc) == "table" then
						for _, pk in sorted_keys(st.desc) do
							local e = st.desc[pk]
							local w = e.w or {}
							if next(w) ~= nil then
								local pd, root = {}, {}
								local ok = pcall(ex.desc_back, ex, sorted_keys(w), n.descendants or {}, pd, root)
								local nk = 0
								for _ in pd do
									nk += 1
								end
								if ok and next(root) == nil and nk == 1 and equal(pd[pk], e.v) then
									st.desc[pk] = nil
								end
							end
						end
						if next(st.desc) == nil then
							st.desc = nil
						end
						if next(st) == nil then
							n[M.STASH] = nil
						end
					end
					walk(n.children)
				end
			end
		end
		walk(out_roots)
	end
	local design: any = { version = "1.0", children = out_roots }
	if next(tokens) ~= nil then
		design.tokens = tokens
	end
	if themes ~= nil and not empty(themes) then
		design.themes = themes
	end
	if type(doc.zeron) == "table" and not is_list(doc) then
		for k, v in doc.zeron do
			if not VU_DOC_KEYS[k] then
				design[k] = copy(v)
			end
		end
	end
	local lp = stash.lab_pages
	-- (one page as the Lab's implicit one: nothing to store)
	if lp and #lp == 1 and lp[1].id == Pages.IMPLICIT and lp[1].name == "Page 1" then
		for _, r in out_roots do
			r.page = nil
		end
	elseif lp and #lp > 0 then
		design.pages = lp
		Pages.normalize(design)
	end
	stash.lab_pages = nil
	design[M.STASH] = stash
	return design, W.list()
end

-- ── toDesignFile ───────────────────────────────────────────────────────────────

function stroke_form(st: any, form: string): string
	return st.stroke or (if form == "classic" and st.version ~= nil then "object" else "fills")
end

local function is_design_file(doc: any): boolean
	if type(doc) ~= "table" then
		return false
	end
	if is_list(doc) then
		local n = doc[1]
		return type(n) == "table" and n.type ~= nil and n.type ~= "instance"
	end
	if doc.tokens ~= nil or doc[M.STASH] ~= nil then
		return false
	end
	if doc.variables ~= nil then
		return true
	end
	return type(doc.version) == "string" and string.match(doc.version, "^2%.") ~= nil
end

function Exp:design_file_id(vid: any): any
	if type(vid) ~= "string" then
		return vid
	end
	return self.to_design_file[vid] or vid
end

-- First pass: ids back to the format's, wrappers' inner ids.
function Exp:scan(l: any)
	for _, n in list(l) do
		if type(n) == "table" then
			local st = n[M.STASH]
			if type(st) == "table" then
				if type(st.id) == "string" and type(n.id) == "string" and not self.design_file_used[st.id] then
					self.to_design_file[n.id] = st.id
					self.design_file_used[st.id] = true
				end
				if type(st.wrap) == "string" then
					self.inner_ids[st.wrap] = true
					self.wrap_of[n.id] = st.wrap
				end
			end
			if type(n.id) == "string" and self.to_design_file[n.id] == nil then
				self.design_file_used[n.id] = true
			end
			self:scan(n.children)
		end
	end
end

-- Vu-only keys into metadata.vu.
function Exp:vu_only(out: any, keys: { string })
	if #keys == 0 then
		return
	end
	if self.opts.vuMeta == false then
		for _, k in keys do
			out[k] = nil
		end
		return
	end
	local md = if type(out.metadata) == "table" then out.metadata else { type = "zeron" }
	md.vu = if type(md.vu) == "table" then md.vu else {}
	for _, k in keys do
		md.vu[k] = out[k]
		out[k] = nil
	end
	out.metadata = md
end

-- Keys of a Vu node or override as the format's (in place). `node`: a whole node.
function Exp:props(out: any, vtype: string?, node: boolean)
	if out.absolute ~= nil then
		local a = out.absolute
		out.absolute = nil
		if a == true then
			out.layoutPosition = "absolute"
		elseif not node then
			out.layoutPosition = "auto"
		end
	end
	if out.inProgress ~= nil then
		local p = out.inProgress
		out.inProgress = nil
		if vtype == "frame" or vtype == nil then
			out.placeholder = p == true
		end
	end
	if out.stroke ~= nil then
		local s = out.stroke
		out.stroke = nil
		if type(s) == "table" and s.fill ~= nil then
			s = copy(s)
			s.fill = fills_out(s.fill)
		end
		stroke_out(s, self.stroke_form, out)
	end
	if out.fill ~= nil then
		out.fill = fills_out(out.fill)
	end
	if out.icon ~= nil and (vtype == "icon" or vtype == nil or vtype == "instance") then
		local lib, name, why = icon_out(out.icon)
		if why then
			self.W.add("icon:" .. why, why, out.id)
		end
		out.icon = name
		if lib then
			out.library = lib
		end
	end
	if type(out.textGrowth) == "string" then
		out.textGrowth = string.gsub(out.textGrowth, "_", "-")
	end
	local vu = {}
	for k in out do
		if type(k) == "string" and string.sub(k, 1, 2) == "__" then
			out[k] = nil
		elseif VU_ONLY[k] then
			table.insert(vu, k)
		end
	end
	table.sort(vu)
	self:vu_only(out, vu)
end

-- Kept originals back where Vu still has what they became.
function Exp:restore(out: any, vn: any, st: any)
	if type(st.keep) ~= "table" then
		return
	end
	for vk, e in st.keep do
		if type(e) == "table" and equal(vn[vk], e.w) then
			for _, pk in (PRODUCES[vk] or { vk }) do
				out[pk] = nil
			end
			for pk, pv in (e.p or {}) do
				out[pk] = copy(pv)
			end
		end
	end
end

function Exp:node(vn: any, ptype: string?): any
	if type(vn) ~= "table" then
		return nil
	end
	local st = if type(vn[M.STASH]) == "table" then vn[M.STASH] else {}
	if type(st.wrap) == "string" then
		return self:unwrap(vn, st, ptype)
	end
	if type(st.node) == "table" then
		return self:unplace(vn, st)
	end
	local vt = vn.type
	if not VU_TYPES[vt] then
		self.W.add("vu-type", `a "{tostring(vt)}" node has no the file format form; written as it is`, vn.id)
	end
	local out: any = {}
	for k, v in vn do
		if k ~= M.STASH and k ~= "children" then
			out[k] = copy(v)
		end
	end
	out.id = self:design_file_id(vn.id)
	local ptype_out = vt
	if vt == "instance" then
		return self:ref(vn, st, out)
	elseif vt == "frame" then
		if st.type == "group" then
			local plain = out.layout == nil or out.layout == "none"
			for _, k in { "fill", "stroke", "cornerRadius", "padding", "gap", "clip", "width", "height", "justifyContent", "alignItems", "reusable" } do
				if out[k] ~= nil then
					plain = false
				end
			end
			if plain then
				ptype_out = "group"
				out.layout = nil
			end
		elseif st.type == "variants" then
			ptype_out = "variants"
			out.reusable = copy(st.axes)
		end
		if ptype_out == "frame" or ptype_out == "variants" then
			if out.layout == nil then
				out.layout = "none"
			end
		end
	elseif vt == "icon" and st.type == "icon_font" then
		ptype_out = "icon_font"
	elseif vt == "path" and st.type == "line" then
		ptype_out = "line"
	end
	out.type = ptype_out
	-- variant sets
	if out.variant ~= nil then
		if ptype == "variants" and type(out.variant) == "table" and type(out.variant.props) == "table" then
			out.reusable = copy(out.variant.props)
			out.variant = nil
		else
			self:vu_only(out, { "variant" })
		end
	elseif out.reusable == true and type(st.reusable) == "table" and ptype == "variants" then
		out.reusable = copy(st.reusable)
	end
	if st.reusable == false and out.reusable == nil then
		out.reusable = false
	end
	self:props(out, vt, true)
	self:restore(out, vn, st)
	if st.flow == true and vn.layout == "horizontal" then
		out.layout = nil
	end
	if ptype_out == "icon_font" then
		out.iconFontFamily, out.library = out.library, nil
		out.iconFontName, out.icon = out.icon, nil
		if st.keep and st.keep.icon and equal(vn.icon, st.keep.icon.w) then
			for pk, pv in st.keep.icon.p do
				out[pk] = copy(pv)
			end
		end
	end
	if vn.children ~= nil then
		local kids = {}
		local cp = ptype_out
		if ptype == "variants" and ptype_out ~= "variants" and out.reusable == nil then
			cp = "variants"
		end
		for _, c in list(vn.children) do
			local k = self:node(c, cp)
			if k then
				table.insert(kids, k)
			end
		end
		out.children = kids
	end
	if type(st.inline) == "table" then
		return self:reref(out, st.inline)
	end
	return out
end

-- A wrapper frame back to the reusable node it holds.
function Exp:unwrap(vn: any, st: any, ptype: string?): any
	local inner = nil
	for _, c in list(vn.children) do
		if type(c) == "table" and c.id == st.wrap then
			inner = c
		end
	end
	if inner == nil or #list(vn.children) ~= 1 then
		local plain = copy(vn)
		plain[M.STASH].wrap = nil
		self.W.add("wrap", "a Component's frame was changed in Vu; written as a frame", vn.id)
		return self:node(plain, ptype)
	end
	local p = self:node(inner, nil)
	p.id = self:design_file_id(vn.id)
	p.reusable = if type(st.reusable) == "table" then copy(st.reusable) else true
	if vn.variant ~= nil and ptype == "variants" and type(vn.variant.props) == "table" then
		p.reusable = copy(vn.variant.props)
	end
	for k in COMMON do
		if k ~= "id" and vn[k] ~= nil then
			p[k] = copy(vn[k])
		end
	end
	p.absolute = nil
	if vn.absolute == true then
		p.layoutPosition = "absolute"
	end
	p.inProgress = nil
	if vn.inProgress == true and (p.type == "frame" or p.type == "variants") then
		p.placeholder = true
	end
	for _, k in { "width", "height" } do
		-- (a fallback size the frame took stays the inner node's sizing)
		if type(vn[k]) == "number" and not (type(st.fb) == "table" and st.fb[k] == vn[k]) then
			p[k] = vn[k]
		end
	end
	local vu = {}
	for k in vn do
		if VU_ONLY[k] or (k == "variant" and ptype ~= "variants") then
			p[k] = copy(vn[k])
			table.insert(vu, k)
		end
	end
	self:vu_only(p, vu)
	return p
end

-- A placeholder frame back to the node it stands for.
function Exp:unplace(vn: any, st: any): any
	local p = copy(st.node)
	p.id = self:design_file_id(vn.id)
	for _, k in { "x", "y", "width", "height", "name", "enabled", "opacity", "rotation", "flipX", "flipY", "theme" } do
		if vn[k] ~= nil or p[k] ~= nil then
			if not (k == "name" and vn.name == p.type and p.name == nil) then
				p[k] = copy(vn[k])
			end
		end
	end
	if vn.absolute == true then
		p.layoutPosition = "absolute"
	elseif p.layoutPosition == "absolute" then
		p.layoutPosition = nil
	end
	-- the text drawn for a note or a prompt, as edited
	local function named(name: string): any
		local hit = nil
		local function go(l, depth)
			for _, c in list(l) do
				if hit == nil and type(c) == "table" and depth < 4 then
					if c.type == "text" and c.name == name and type(c.content) == "string" then
						hit = c
					end
					go(c.children, depth + 1)
				end
			end
		end
		go(vn.children, 0)
		return hit
	end
	if p.type == "note" then
		local fill = vn.fill
		if type(fill) == "string" and fill ~= (p.color or "#FEE484") then
			p.color = fill
		end
		local c = named("content")
		if c == nil then
			for _, k in list(vn.children) do
				if type(k) == "table" and k.type == "text" and type(k.content) == "string" then
					c = k
				end
			end
		end
		if c and (c.content ~= "" or type(p.content) == "string") then
			p.content = c.content
		end
	elseif p.type == "prompt" then
		local c, m = named("content"), named("model")
		if c and (c.content ~= "" or type(p.content) == "string") then
			p.content = c.content
		end
		if m and m.content ~= "" and type(p.model) == "string" then
			p.model = m.content
		end
	end
	return p
end

-- A frame drawn for a ref with children back to that ref.
function Exp:reref(out: any, inl: any): any
	local r: any = { type = "ref", id = out.id, ref = inl.ref, variant = copy(inl.variant), children = out.children, descendants = copy(inl.desc) }
	local own = {}
	for _, k in (inl.own or {}) do
		own[k] = true
	end
	local base = inl.base or {}
	for k, v in out do
		if k ~= "id" and k ~= "type" and k ~= "children" then
			if own[k] or not equal(v, base[k]) then
				r[k] = v
			end
		end
	end
	return r
end

-- Vu overrides (keys `vks` of `vd`) into the format's: `pd` by the file format key, `root`
-- for those on a wrapped Component's drawn root.
function Exp:desc_back(vks: { string }, vd: any, pd: any, root: any)
	for _, vk in vks do
		local val = vd[vk]
		local segs = {}
		for _, s in split(vk, "/") do
			if not self.inner_ids[s] then
				table.insert(segs, self:design_file_id(s))
			end
		end
		local pv
		if type(val) == "table" and val.type ~= nil then
			pv = self:node(val, nil)
		elseif type(val) == "table" then
			pv = copy(val)
			self:props(pv, nil, false)
		else
			pv = val
		end
		if #segs == 0 then
			if type(pv) == "table" then
				for k, v in pv do
					root[k] = v
				end
			end
		else
			local key = table.concat(segs, "/")
			if type(pd[key]) == "table" and type(pv) == "table" and pv.type == nil and pd[key].type == nil then
				for k, v in pv do
					pd[key][k] = v
				end
			else
				pd[key] = pv
			end
		end
	end
end

-- An Instance back to a ref.
function Exp:ref(vn: any, st: any, out: any): any
	out.type = "ref"
	local vref = out.ref
	out.ref = self:design_file_id(vref)
	if type(st.vref) == "table" and vn.ref == st.vref.w then
		out.ref = st.vref.ref
		out.variant = copy(st.vref.variant)
	elseif st.variant ~= nil then
		out.variant = copy(st.variant)
	end
	if st.reusable == false then
		out.reusable = false
	end
	local vd = if type(vn.descendants) == "table" then vn.descendants else {}
	out.descendants = nil
	local pd = {}
	local used = {}
	for _, pk in sorted_keys(st.desc or {}) do
		local e = st.desc[pk]
		local all = true
		for vk, wv in (e.w or {}) do
			if not same_as(vd[vk], wv) then
				all = false
			end
		end
		local gone = false
		if next(e.w or {}) == nil then
			-- kept for the file format only: back unless Vu now overrides that key
			gone = vd[pk] ~= nil
		end
		if all and not gone then
			pd[pk] = copy(e.v)
			for vk in (e.w or {}) do
				used[vk] = true
			end
		end
	end
	local root = {}
	local rest = {}
	for _, vk in sorted_keys(vd) do
		if not used[vk] then
			table.insert(rest, vk)
		end
	end
	self:desc_back(rest, vd, pd, root)
	self:props(out, "instance", true)
	for k, v in root do
		out[k] = v
	end
	self:restore(out, vn, st)
	if next(pd) ~= nil then
		out.descendants = pd
	end
	return out
end

function M.toDesignFile(design: any, opts: any?): (any?, { string })
	opts = opts or {}
	local W = warner()
	if type(design) ~= "table" then
		return nil, { "a design is a table" }
	end
	if is_design_file(design) then
		return copy(design), {}
	end
	local st = if type(design[M.STASH]) == "table" then design[M.STASH] else {}
	local form = opts.form or st.form or "pages"
	if form == "example" and opts.form == nil then
		form = "pages"
	end
	-- (lane 02) several Lab pages are the file format pages whatever the source form
	if opts.form == nil and #Pages.list(design) > 1 then
		form = "pages"
	end
	local self = setmetatable({ opts = opts, W = W, to_design_file = {}, design_file_used = {}, inner_ids = {}, wrap_of = {} }, Exp)
	self.stroke_form = stroke_form(st, form)
	self:scan(design.children)
	local roots, page_of = {}, {}
	local lab_page = Pages.root_pages(design)
	for _, n in list(design.children) do
		-- (lane 14) linked library roots go back as `imports`, not pages
		if Pages.is_linked(n) then
			continue
		end
		local p = self:node(n, nil)
		if p then
			p.page = nil
			table.insert(roots, p)
			local s = if type(n) == "table" then n[M.STASH] else nil
			page_of[p] = if type(n) == "table" and design.pages ~= nil then lab_page[n.id] elseif type(s) == "table" then s.page else nil
		end
	end
	-- variables
	local vars = {}
	local renames = if type(st.renames) == "table" then st.renames else {}
	local kept = if type(st.vars) == "table" then st.vars else {}
	for name, e in kept do
		if type(e) == "table" and e.skip then
			vars[e.n or name] = copy(e.v)
		end
	end
	for _, name in sorted_keys(design.tokens or {}) do
		local tok = design.tokens[name]
		local e = kept[name]
		if type(e) == "table" and not e.skip and equal(tok, e.w) then
			vars[e.n or name] = copy(e.v)
		else
			local def = copy(tok)
			if type(def) == "table" and type(def.value) == "table" then
				for _, c in def.value do
					if type(c) == "table" and empty(c.theme) then
						c.theme = nil
					end
				end
			end
			vars[renames[name] or name] = def
		end
	end
	if next(renames) ~= nil then
		local map = {}
		for v, p in renames do
			map[v] = p
		end
		rename_refs(roots, map)
		for _, def in vars do
			if type(def) == "table" then
				rename_refs(def.value, map)
			end
		end
	end
	if form == "example" then
		if next(vars) ~= nil then
			W.add("example-vars", "an example has no variables; its variable references are left as they are")
		end
		return roots, W.list()
	end
	local out: any = {}
	for k, v in (st.extra or {}) do
		out[k] = copy(v)
	end
	out.version = if form == st.form and type(st.version) == "string" then st.version else M.VERSION
	if design.themes ~= nil and not empty(design.themes) then
		out.themes = copy(design.themes)
	end
	if st.imports ~= nil and not empty(st.imports) then
		out.imports = copy(st.imports)
	end
	if next(vars) ~= nil then
		out.variables = vars
	end
	if form == "pages" and design.pages ~= nil then
		-- Lab pages in their order and names; a file page's other keys back by id
		local kept_by = {}
		for _, info in (st.pages or {}) do
			if type(info) == "table" then
				kept_by[info.lab or info.id or ""] = info
			end
		end
		local pages, by = {}, {}
		for _, lp in Pages.list(design) do
			local info = kept_by[lp.id]
			local pg = if info then copy(info) else {}
			local was = pg.lab
			pg.lab = nil
			pg.type = "page"
			pg.id = if was then pg.id else lp.id
			pg.name = lp.name
			pg.children = {}
			table.insert(pages, pg)
			by[lp.id] = pg
		end
		for _, r in roots do
			local pg = by[page_of[r]] or pages[1]
			table.insert(pg.children, r)
		end
		out.children = pages
	elseif form == "pages" then
		local pages, by = {}, {}
		for _, info in (st.pages or {}) do
			if type(info) == "table" then
				local pg = copy(info)
				pg.lab = nil
				pg.type = "page"
				pg.children = {}
				table.insert(pages, pg)
				if pg.id ~= nil then
					by[pg.id] = pg
				end
			end
		end
		if #pages == 0 then
			local id, k = "page", 1
			while self.design_file_used[id] do
				k += 1
				id = "page" .. k
			end
			pages[1] = { type = "page", id = id, name = "Page 1", children = {} }
		end
		for _, r in roots do
			local pg = by[page_of[r]] or pages[1]
			table.insert(pg.children, r)
		end
		out.children = pages
	else
		out.children = roots
	end
	-- Vu's own document data
	local vu = nil
	for k, v in design do
		if not VU_DOC_KEYS[k] and type(k) == "string" then
			vu = vu or {}
			vu[k] = copy(v)
		end
	end
	if vu and opts.vuMeta ~= false then
		out.zeron = vu
		W.add("zeron", "Vu's document data (" .. table.concat(sorted_keys(vu), ", ") .. ") kept under the document's \"zeron\" key")
	end
	return out, W.list()
end

return M
