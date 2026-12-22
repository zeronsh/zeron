--!nonstrict
local SavedNames = require("./saved_names")
-- Project GLSL shaders (version 2.x shader fills and shader effects) in the Lab.
--
-- A source is stored once, content addressed (`lab_shaders`), and a layer
-- refers to it by key:
--   fill:   {type="image", url="lab:custom/<key>", mode="stretch",
--            file={as=url, shader={type="shader", url="shaders/x.glsl", uniforms={...}}, labTime=?}}
--   effect: {type="shader", url="shaders/x.glsl", uniforms={...}, labKey="<key>"}
-- Editing a source makes a new key, so undo, redo and history restore the
-- exact previous program. The plugin never compiles GLSL: the local worker
-- (design-lab/shaders/custom.cjs) compiles and runs it in a sandboxed,
-- offline, software-rendered browser page with size, time and memory caps.
-- This module only parses declarations (the format's annotation rules), checks the
-- limits and builds the transport keys. No ui, no service at load time.
local M = {}

M.MAX_SOURCE = 65536
M.MAX_LINES = 4000
M.MAX_UNIFORMS = 32
M.MAX_SAMPLERS = 4
M.MAX_NAME = 64
M.EXPORT_TIME = 0 -- seconds of a still when the layer gives none
M.MAX_CHAIN = 4 -- shader effects drawn on one layer

local TYPES = {
	float = true, int = true, bool = true, vec2 = true, vec3 = true, vec4 = true,
	ivec2 = true, ivec3 = true, ivec4 = true, sampler2D = true,
}
local AUTO = { resolution = true, time = true, mouse = true }

-- ── hashing ──────────────────────────────────────────────────────────────

-- Two independent 32-bit FNV-1a passes: 16 hex characters. Collisions are
-- checked against the stored text (M.put).
function M.hash(s: string): string
	local a, b = 2166136261, bit32.bxor(2166136261, 0x5bd1e995)
	for i = 1, #s do
		local c = string.byte(s, i)
		-- (FNV prime 2^24 + 403, kept within doubles' exact range)
		a = bit32.bxor(a, c)
		a = (bit32.lshift(a, 24) + a * 403) % 4294967296
		b = bit32.bxor(b, (c + i) % 256)
		b = (bit32.lshift(b, 24) + b * 403) % 4294967296
	end
	return string.format("%08x%08x", a, b)
end

-- ── source checks ────────────────────────────────────────────────────────

-- Comments blanked (newlines kept) so offsets and lines stay true.
local function mask(src: string): string
	local out = table.create(#src)
	local i, n = 1, #src
	while i <= n do
		local c = string.sub(src, i, i + 1)
		if c == "//" then
			local j = string.find(src, "\n", i, true) or (n + 1)
			table.insert(out, string.rep(" ", j - i))
			i = j
		elseif c == "/*" then
			local j = string.find(src, "*/", i + 2, true)
			local stop = if j then j + 1 else n
			local chunk = string.sub(src, i, stop)
			table.insert(out, (string.gsub(chunk, "[^\n]", " ")))
			i = stop + 1
		else
			table.insert(out, string.sub(src, i, i))
			i += 1
		end
	end
	return table.concat(out)
end
M._mask = mask

local function line_at(src: string, offset: number): number
	local _, count = string.gsub(string.sub(src, 1, offset - 1), "\n", "")
	return count + 1
end

local function num(what: string, s: string): number
	local v = tonumber((string.gsub(s, "^%s+", "")):match("^[-+]?[%d%.]+[eE]?[-+]?%d*") or "")
	if v == nil or v ~= v or v == math.huge or v == -math.huge then
		error(`{what} got non-numeric value: '{s}'`, 0)
	end
	return v
end

local function list(s: string): { string }
	local out = {}
	for part in string.gmatch(s, "[^,]+") do
		local t = string.match(part, "^%s*(.-)%s*$")
		if t ~= "" then
			table.insert(out, t)
		end
	end
	return out
end

local function default_value(s: string): any
	local t = string.match(s, "^%s*(.-)%s*$")
	if t == "" then
		error("@default requires a value", 0)
	end
	if t == "true" then return true end
	if t == "false" then return false end
	if string.sub(t, 1, 1) == "#" then
		if not string.match(t, "^#%x+$") then
			error(`@default invalid hex literal: '{t}'`, 0)
		end
		return t
	end
	local parts = list(t)
	if #parts == 1 then
		local n = tonumber(parts[1])
		return if n ~= nil then n else parts[1]
	end
	local out = {}
	for i, p in parts do
		out[i] = num("@default", p)
	end
	return out
end

-- One doc comment's directives (the format's rules: one or more `@name args` a line,
-- an argument list may be parenthesized).
local function directives(body: string): any
	local a = {}
	for raw in string.gmatch(body .. "\n", "([^\n]*)\n") do
		local line = string.match((string.gsub(raw, "^%s*%*%s?", "")), "^%s*(.-)%s*$")
		local rest = line
		while rest ~= "" do
			local name, after = string.match(rest, "^@(%w+)%s*(.*)$")
			if not name then
				break
			end
			local args
			if string.sub(after, 1, 1) == "(" then
				local depth, close = 0, nil
				for k = 1, #after do
					local ch = string.sub(after, k, k)
					if ch == "(" then depth += 1 elseif ch == ")" then
						depth -= 1
						if depth == 0 then close = k; break end
					end
				end
				if not close then
					error(`Unterminated argument list in annotation: '{after}'`, 0)
				end
				args, rest = string.sub(after, 2, close - 1), (string.gsub(string.sub(after, close + 1), "^%s+", ""))
			else
				local at = string.find(after, "@", 1, true)
				if at then
					args, rest = string.match(string.sub(after, 1, at - 1), "^%s*(.-)%s*$"), string.sub(after, at)
				else
					args, rest = string.match(after, "^%s*(.-)%s*$"), ""
				end
			end
			local function bare()
				if args ~= "" then error(`@{name} takes no arguments`, 0) end
				a[name] = true
			end
			if name == "color" or name == "resolution" or name == "time" or name == "mouse"
				or name == "sdf" or name == "content" or name == "backdrop" then
				bare()
			elseif name == "min" or name == "max" then
				if args == "" then error(`@{name} requires a numeric argument`, 0) end
				a[name] = num("@" .. name, args)
			elseif name == "range" then
				local p = list(args)
				if #p ~= 2 then error("@range expects 2 numeric arguments", 0) end
				a.min, a.max = num("@range", p[1]), num("@range", p[2])
			elseif name == "default" then
				a.default = default_value(args)
			elseif name == "mipmap" then
				if args == "" or args == "true" then a.mipmap = true
				elseif args == "false" then a.mipmap = false
				else error("@mipmap takes true or false", 0) end
			elseif name == "label" then
				if args == "" then error("@label requires a value", 0) end
				a.label = string.sub(args, 1, 64)
			else
				error(`Unknown annotation directive: @{name}`, 0)
			end
		end
	end
	return a
end

local function doc_before(src: string, offset: number): string?
	local k = offset - 1
	while k >= 1 and string.find(string.sub(src, k, k), "^%s$") do
		k -= 1
	end
	if k < 4 or string.sub(src, k - 1, k) ~= "*/" then
		return nil
	end
	local open = nil
	local r = k - 2
	while r >= 2 do
		if string.sub(src, r - 1, r) == "/*" then
			open = r
			break
		end
		r -= 1
	end
	if not open then
		return nil
	end
	local body = string.sub(src, open + 1, k - 2)
	if string.sub(body, 1, 1) ~= "*" then
		return nil
	end
	return string.sub(body, 2)
end

local function hex_of(v: { number }): string
	local out = "#"
	for _, x in v do
		out ..= string.format("%02x", math.floor(math.clamp(x, 0, 1) * 255 + 0.5))
	end
	return out
end

-- the format's per-type rules (a uniform's kind, its control and its default).
local function classify(name: string, glsl: string, a: any): any
	local function no_color() if a.color then error(`Uniform '{name}': @color only valid for vec3/vec4`, 0) end end
	local function no_range() if a.min ~= nil or a.max ~= nil then error(`Uniform '{name}': @range/@min/@max is not valid for '{glsl}'`, 0) end end
	local function no_mip() if a.mipmap ~= nil then error(`Uniform '{name}': @mipmap is not valid for '{glsl}'`, 0) end end
	local u = { name = name, glsl = glsl, label = a.label }
	if a.color then
		if glsl ~= "vec3" and glsl ~= "vec4" then error(`Uniform '{name}': @color requires vec3 or vec4`, 0) end
		no_range(); no_mip()
		u.kind, u.alpha = "color", glsl == "vec4"
		local d = a.default
		if d == nil then
			d = if glsl == "vec3" then "#ffffff" else "#ffffffff"
		elseif type(d) == "table" then
			if #d ~= (if glsl == "vec3" then 3 else 4) then error(`Uniform '{name}': @color @default needs {if glsl == "vec3" then 3 else 4} numbers`, 0) end
			d = hex_of(d)
		elseif type(d) ~= "string" or string.sub(d, 1, 1) ~= "#" then
			error(`Uniform '{name}': @color @default must be a hex color`, 0)
		end
		u.default = d
		return u
	end
	for key in AUTO do
		if a[key] then
			local want = if key == "time" then "float" else "vec2"
			if glsl ~= want and not (key ~= "time" and glsl == "ivec2") then
				error(`Uniform '{name}': @{key} requires {if key == "time" then "float" else "vec2 or ivec2"}`, 0)
			end
			no_color(); no_range(); no_mip()
			if key ~= "resolution" and a.default ~= nil then error(`Uniform '{name}': @{key} does not support @default`, 0) end
			u.kind = key
			return u
		end
	end
	if a.sdf then
		if glsl ~= "sampler2D" then error(`Uniform '{name}': @sdf requires sampler2D`, 0) end
		no_color(); no_range()
		if a.default ~= nil then error(`Uniform '{name}': @sdf does not support @default`, 0) end
		if a.mipmap ~= nil then error(`Uniform '{name}': @sdf does not support @mipmap`, 0) end
		u.kind = "sdf"
		return u
	end
	if a.content or a.backdrop then
		local which = if a.content then "@content" else "@backdrop"
		if glsl ~= "sampler2D" then error(`Uniform '{name}': {which} requires sampler2D`, 0) end
		no_color(); no_range()
		if a.default ~= nil then error(`Uniform '{name}': {which} does not support @default`, 0) end
		u.kind, u.mipmap, u.default, u.fixed = "sampler", a.mipmap == true, if a.content then (SavedNames.SAMPLER_PREFIX .. "object") else (SavedNames.SAMPLER_PREFIX .. "background"), true
		return u
	end
	if glsl == "float" or glsl == "int" then
		no_color(); no_mip()
		if a.default ~= nil and type(a.default) ~= "number" then error(`Uniform '{name}': @default must be a single number`, 0) end
		u.kind, u.min, u.max = glsl, a.min, a.max
		u.default = a.default or 0
		if glsl == "int" then
			u.default = if u.default < 0 then math.ceil(u.default) else math.floor(u.default)
		end
		if u.min and u.max and u.min > u.max then error(`Uniform '{name}': @min is above @max`, 0) end
		return u
	elseif glsl == "bool" then
		no_color(); no_range(); no_mip()
		if a.default ~= nil and type(a.default) ~= "boolean" then error(`Uniform '{name}' is bool, @default must be true or false`, 0) end
		u.kind, u.default = "bool", a.default == true
		return u
	elseif glsl == "sampler2D" then
		no_color(); no_range()
		if a.default ~= nil and a.default ~= (SavedNames.SAMPLER_PREFIX .. "object") and a.default ~= (SavedNames.SAMPLER_PREFIX .. "background") then
			error(`Uniform '{name}': sampler2D @default must be @background or @object`, 0)
		end
		u.kind, u.mipmap, u.default = "sampler", a.mipmap == true, a.default
		return u
	end
	-- vecN / ivecN
	no_range(); no_mip()
	local dims = tonumber(string.sub(glsl, -1)) :: number
	local d = a.default
	if d ~= nil then
		if type(d) ~= "table" or #d ~= dims then error(`Uniform '{name}': @default needs {dims} numbers`, 0) end
	else
		d = table.create(dims, 0)
	end
	u.kind, u.dims, u.integer, u.default = "vec", dims, string.sub(glsl, 1, 1) == "i", d
	return u
end

-- { uniforms, errors = {{line, message}}, warnings }. errors empty: the
-- declarations follow the format's rules and the limits. Compilation itself is the
-- worker's (it reports GLSL errors with the same line numbers).
function M.parse(src: any): any
	local errors, warnings, uniforms = {}, {}, {}
	local function err(line: number, message: string)
		if #errors < 32 then
			table.insert(errors, { line = line, message = string.sub(message, 1, 300) })
		end
	end
	if type(src) ~= "string" or src == "" then
		err(1, "The shader is empty")
		return { uniforms = uniforms, errors = errors, warnings = warnings }
	end
	if #src > M.MAX_SOURCE then
		err(1, `Keep shader source under {M.MAX_SOURCE // 1024} KiB`)
		return { uniforms = uniforms, errors = errors, warnings = warnings }
	end
	if string.find(src, "%z") then
		err(1, "The shader contains a NUL character")
		return { uniforms = uniforms, errors = errors, warnings = warnings }
	end
	local _, lines = string.gsub(src, "\n", "")
	if lines + 1 > M.MAX_LINES then
		err(M.MAX_LINES, `Keep shaders under {M.MAX_LINES} lines`)
	end
	local code = mask(src)
	for at, directive, rest in string.gmatch(code, "()#%s*(%a+)([^\n]*)") do
		local line = line_at(src, at)
		if directive == "version" then
			local v = string.match(rest, "^%s*(%d+)")
			if v ~= "100" then
				err(line, "Use a WebGL 1.0 shader (#version 100), as the reference editor does")
			end
		elseif directive == "include" then
			err(line, "#include is not available. Paste the code into this file")
		elseif directive == "extension" then
			local ext = string.match(rest, "^%s*([%w_]+)")
			if ext ~= "GL_OES_standard_derivatives" then
				err(line, `Extension {ext or "?"} is not available`)
			end
		end
	end
	if not string.find(code, "void%s+main%s*%(") then
		err(1, "Add a void main() entry point")
	end
	if not string.find(code, "gl_FragColor") then
		err(1, "Write the result to gl_FragColor")
	end
	local samplers, seen = 0, {}
	local pos = 1
	while true do
		local s, e = string.find(code, "%f[%w_]uniform%f[^%w_]", pos)
		if not s then break end
		pos = e + 1
		local semi = string.find(code, ";", e, true)
		if not semi then
			err(line_at(src, s), "A uniform declaration is missing its ;")
			break
		end
		local decl = string.sub(code, e + 1, semi - 1)
		local line = line_at(src, s)
		local words = {}
		for w in string.gmatch((string.gsub(decl, ",", " , ")), "[^%s]+") do
			table.insert(words, w)
		end
		local k = 1
		while words[k] == "lowp" or words[k] == "mediump" or words[k] == "highp" do
			k += 1
		end
		local glsl = words[k]
		if not glsl or not TYPES[glsl] then
			err(line, `Unsupported uniform type: {glsl or "?"}`)
			continue
		end
		local names = {}
		local rest = table.concat(words, " ", k + 1)
		for part in string.gmatch(rest, "[^,]+") do
			local nm = string.match(part, "^%s*([%a_][%w_]*)%s*$")
			if not nm then
				err(line, `Use one plain name per uniform ({string.match(part, "^%s*(.-)%s*$")}): arrays are not supported`)
			else
				table.insert(names, nm)
			end
		end
		local annotations = {}
		local body = doc_before(src, s)
		if body then
			local ok, res = pcall(directives, body)
			if ok then annotations = res else err(line, tostring(res)) end
		end
		for _, nm in names do
			if seen[nm] then
				err(line, `Uniform '{nm}' is declared twice`)
				continue
			end
			if #nm > M.MAX_NAME or string.sub(nm, 1, 3) == "gl_" or string.sub(nm, 1, 5) == "_lab_" then
				err(line, `Rename uniform '{string.sub(nm, 1, 40)}'`)
				continue
			end
			seen[nm] = true
			local ok, u = pcall(classify, nm, glsl, annotations)
			if not ok then
				err(line, tostring(u))
				continue
			end
			u.line = line
			if u.kind == "sampler" or u.kind == "sdf" then
				samplers += 1
			end
			if not u.label and not AUTO[u.kind] then
				local words2 = string.gsub(string.gsub(nm, "^u_", ""), "_", " ")
				words2 = string.gsub(words2, "(%l)(%u)", "%1 %2")
				u.label = string.upper(string.sub(words2, 1, 1)) .. string.sub(words2, 2)
			end
			table.insert(uniforms, u)
		end
	end
	if #uniforms > M.MAX_UNIFORMS then
		err(1, `Use at most {M.MAX_UNIFORMS} uniforms`)
	end
	if samplers > M.MAX_SAMPLERS then
		err(1, `Use at most {M.MAX_SAMPLERS} textures`)
	end
	-- (a reserved identifier would collide with the worker's own wrapper)
	local reserved = string.match(code, "%f[%w_](_lab_[%w_]*)")
	if reserved then
		err(1, `Rename {reserved}: the _lab_ prefix is reserved`)
	end
	return { uniforms = uniforms, errors = errors, warnings = warnings }
end

-- A short layer name from a path or the first comment line.
function M.name_of(path: any, src: any): string
	local n = if type(path) == "string" then string.match(path, "([^/\\]+)$") else nil
	n = n and string.gsub(n, "%.[%w]+$", "")
	if (not n or n == "") and type(src) == "string" then
		n = string.match(src, "^%s*/%*+%s*([%w][%w %-_]*)") or string.match(src, "^%s*//%s*([%w][%w %-_]*)")
	end
	n = string.gsub(n or "shader", "[^%w%-_]", "-")
	n = string.sub(string.lower(n), 1, 48)
	return if n == "" then "shader" else n
end

-- The project path a design file export writes the source to.
function M.path_of(name: string): string
	return "shaders/" .. M.name_of(name) .. ".glsl"
end

-- ── storage (service only) ───────────────────────────────────────────────

local cache = {} -- key -> {source, meta}
local function sql()
	return require("./designs").sql
end
local function schema()
	sql().exec("CREATE TABLE IF NOT EXISTS lab_shaders (key TEXT PRIMARY KEY, source TEXT NOT NULL, name TEXT, at INTEGER)")
end

-- Store a valid source: its key, or nil and the parse result's errors.
function M.put(src: string, name: string?): (string?, any)
	local parsed = M.parse(src)
	if #parsed.errors > 0 then
		return nil, parsed
	end
	schema()
	local key = M.hash(src)
	for attempt = 1, 4 do
		local row = sql().query("SELECT source FROM lab_shaders WHERE key = ?", { key })[1]
		if not row then
			sql().exec("INSERT INTO lab_shaders (key, source, name, at) VALUES (?, ?, ?, ?) ON CONFLICT(key) DO NOTHING",
				{ key, src, M.name_of(name, src), os.time() })
			break
		elseif row.source == src then
			break
		end
		key = M.hash(key .. src .. attempt)
	end
	cache[key] = { source = src, meta = parsed }
	return key, parsed
end

function M.get(key: any): string?
	if type(key) ~= "string" or not string.match(key, "^%x+$") or #key > 32 then
		return nil
	end
	local c = cache[key]
	if c then
		return c.source
	end
	schema()
	local row = sql().query("SELECT source FROM lab_shaders WHERE key = ?", { key })[1]
	if row then
		cache[key] = { source = row.source }
		return row.source
	end
	return nil
end

-- Reads every stored source once, so nothing asks the database later. An
-- agent's snippet runs where nothing may wait (zeron.eval), and drawing a
-- layer there (Simulate, exports) needs its shader's source: after a restart
-- none is held until a Screen using it was shown.
local warmed = false
function M.warm()
	if warmed then
		return
	end
	schema()
	for _, row in sql().query("SELECT key, source FROM lab_shaders") do
		if not cache[row.key] then
			cache[row.key] = { source = row.source }
		end
	end
	warmed = true
end

function M.meta(key: string): any?
	local src = M.get(key)
	if not src then
		return nil
	end
	local c = cache[key]
	if not c.meta then
		c.meta = M.parse(src)
	end
	return c.meta
end

-- Tests and the agent tool may set the store directly.
function M._remember(key: string, src: string)
	cache[key] = { source = src }
end

-- ── layer values ─────────────────────────────────────────────────────────

-- A fill for `key` (url keeps the live id short; the saved stash makes design file
-- exports write a real the file format shader fill again).
function M.fill(key: string, opts: any?): any
	local o = opts or {}
	local url = "lab:custom/" .. key
	return {
		type = "image", url = url, mode = "stretch",
		[SavedNames.KEY] = { as = url, shader = { type = "shader", url = o.path or "shaders/shader.glsl", uniforms = o.uniforms },
			labTime = o.time },
	}
end

function M.effect(key: string, opts: any?): any
	local o = opts or {}
	return { type = "shader", url = o.path or "shaders/shader.glsl", uniforms = o.uniforms, labKey = key }
end

function M.key_of_fill(p: any): string?
	if type(p) ~= "table" then return nil end
	local url = if type(p[SavedNames.KEY]) == "table" and type(p[SavedNames.KEY].as) == "string" then p[SavedNames.KEY].as else p.url
	if type(url) ~= "string" then return nil end
	-- (a still variant: "lab:custom/<key>.<picture>", see shader_still)
	return string.match(url, "^lab:custom/(%x+)$") or string.match(url, "^lab:custom/(%x+)%.[%w_%-]+$")
end

local function finite(x: any): boolean
	return type(x) == "number" and x == x and math.abs(x) <= 1e9
end

-- One uniform's value for the transport, or nil (kept at its default).
local function value_of(u: any, v: any): any
	if u.kind == "bool" then
		if type(v) == "boolean" then return if v then 1 else 0 end
		if finite(v) then return if v ~= 0 then 1 else 0 end
		return if u.default then 1 else 0
	elseif u.kind == "float" or u.kind == "int" then
		local n = if finite(v) then v else u.default
		if u.kind == "int" then n = if n < 0 then math.ceil(n) else math.floor(n) end
		return n
	elseif u.kind == "color" then
		if type(v) == "string" and string.match(v, "^#%x+$") and (#v == 7 or #v == 9) then return string.lower(v) end
		if type(v) == "table" and (#v == 3 or #v == 4) then
			for _, x in v do if not finite(x) then return u.default end end
			return v
		end
		return u.default
	elseif u.kind == "vec" then
		if type(v) == "table" and #v >= 1 and #v <= 4 then
			for _, x in v do if not finite(x) then return u.default end end
			return v
		end
		if type(v) == "string" and string.match(v, "^#%x+$") then return v end
		return u.default
	end
	return nil
end
M.value_of = value_of

-- A sampler's transport binding: "@object", "@background", "@img:<key>" or nil.
local function binding(u: any, v: any, images: any): string?
	local which = if type(v) == "string" and v ~= "" then v else u.default
	if u.fixed then which = u.default end
	if which == (SavedNames.SAMPLER_PREFIX .. "object") then return "@object" end
	if which == (SavedNames.SAMPLER_PREFIX .. "background") then return "@background" end
	if type(which) == "string" and images then
		local src = images[which]
		local k = type(src) == "string" and string.match(src, "^img:([%w%-_]+)$")
		if k then return "@img:" .. k end
	end
	return nil
end

local function encode(v: any): string?
	if finite(v) then
		return if v == math.floor(v) and math.abs(v) < 1e15 then string.format("%d", v) else string.format("%.7g", v)
	end
	if type(v) == "string" then
		if string.match(v, "^[@#][%w:_%-]*$") and #v <= 80 then return '"' .. v .. '"' end
		return nil
	end
	if type(v) == "table" then
		local parts = {}
		for i = 1, #v do
			local e = encode(v[i])
			if not e or type(v[i]) ~= "number" then return nil end
			parts[i] = e
		end
		return "[" .. table.concat(parts, ",") .. "]"
	end
	return nil
end

-- The live id the board streams for a shader layer: "custom/<key>\n\n<json>".
-- The JSON holds every value (defaults included) and the sampler bindings,
-- so equal looks share frames and any change makes a new stream.
function M.live_id(key: string, shader: any, images: any?): string?
	local meta = M.meta(key)
	if not meta or #meta.errors > 0 then
		return nil
	end
	local given = if type(shader) == "table" and type(shader.uniforms) == "table" then shader.uniforms else {}
	local parts = {}
	for _, u in meta.uniforms do
		local v
		if u.kind == "sampler" then
			v = binding(u, given[u.name], images)
		elseif u.kind == "sdf" then
			v = "@sdf"
		elseif not AUTO[u.kind] then
			v = value_of(u, given[u.name])
		end
		local e = if v ~= nil then encode(v) else nil
		if e then
			table.insert(parts, '"' .. u.name .. '":' .. e)
		end
	end
	table.sort(parts)
	local json = "{" .. table.concat(parts, ",") .. "}"
	if #json > 6000 then
		return nil
	end
	return "custom/" .. key .. "\n\n" .. json
end

-- ── the viewing scene (engine/scene.luau, after paint_runtime) ───────────

local serial = 0
local function token(): string
	serial += 1
	return tostring(os.time()) .. "-" .. tostring(serial) .. "-" .. tostring(math.random(1000000000))
end

local function with_size(id: string, w: number, h: number): string
	local base, json = string.match(id, "^([^\n]+)\n[^\n]*\n(.+)$")
	if not base then return id end
	local size = string.format('"@h":%d,"@w":%d', math.max(1, math.floor(h + 0.5)), math.max(1, math.floor(w + 0.5)))
	json = if json == "{}" then "{" .. size .. "}" else "{" .. size .. "," .. string.sub(json, 2)
	return base .. "\n\n" .. json
end

-- A stored still names the live id it was drawn for: its url ends in a
-- signature of that id ("lab:custom/<key>.<picture>-<sig>", shader_still),
-- so a layer whose look, size or turn changed shows it is out of date.
function M.still_sig(id: string): string
	local bare = string.gsub(id, "^filter/[^/]+/", "")
	return string.sub(M.hash(bare), 1, 10)
end

local function sig_of_url(url: any): string?
	return if type(url) == "string" then string.match(url, "^lab:custom/%x+%.%w+%-(%x+)$") else nil
end
M.sig_of_url = sig_of_url

local stills: { [string]: string } = {} -- a still's picture (`img:<key>`) -> signature

-- engine/scene.luau paint(): remembers the signature of a custom fill's still.
function M.note(url: any, images: any?)
	local sig = sig_of_url(url)
	local src = if sig and images then images[url] else nil
	if type(src) == "string" then
		stills[src] = sig :: string
	end
end

-- A turned layer: its map's linear part and its upright box, in the JSON.
local function with_turn(id: string, xf: any, w: number, h: number): (string, any)
	local xs = { 0, xf.a * w, xf.c * h, xf.a * w + xf.c * h }
	local ys = { 0, xf.b * w, xf.d * h, xf.b * w + xf.d * h }
	local x0, x1 = math.min(table.unpack(xs)), math.max(table.unpack(xs))
	local y0, y1 = math.min(table.unpack(ys)), math.max(table.unpack(ys))
	local box = { x = xf.e + x0, y = xf.f + y0, w = math.max(1, x1 - x0), h = math.max(1, y1 - y0) }
	local base, json = string.match(id, "^([^\n]+)\n[^\n]*\n(.+)$")
	if not base then return id, box end
	local turn = string.format('"@bh":%d,"@bw":%d,"@xf":[%s,%s,%s,%s],', math.max(1, math.floor(box.h + 0.5)),
		math.max(1, math.floor(box.w + 0.5)), encode(xf.a) or "1", encode(xf.b) or "0", encode(xf.c) or "0", encode(xf.d) or "1")
	return base .. "\n\n{" .. turn .. string.sub(json, 2), box
end

local function turned(xf: any): boolean
	return type(xf) == "table" and (math.abs(xf.b or 0) > 1e-9 or math.abs(xf.c or 0) > 1e-9
		or math.abs((xf.a or 1) - 1) > 1e-9 or math.abs((xf.d or 1) - 1) > 1e-9)
end

local function roles_of(id: string): { [string]: boolean }
	local r = {}
	if string.find(id, '"@object"', 1, true) then r.object = true end
	if string.find(id, '"@background"', 1, true) then r.background = true end
	if string.find(id, '"@sdf"', 1, true) then r.mask = true end
	return r
end

-- Gives custom paints their size, inputs and capture roles; turns a shader
-- effect into an output layer drawn after the node's subtree, which the
-- board hides while the effect has a frame (tab/draw.luau `fxl`).
function M.scene(out: { any })
	for i = #out, 1, -1 do
		local it = out[i]
		for layer, p in it.fill or {} do
			if type(p.live) ~= "string" then continue end
			local glyph = string.match(p.live, "^glyph/(custom/%x+)\n[^\n]*\n(.+)$")
			local id = p.live
			if glyph then
				local key, json = string.match(p.live, "^glyph/(custom/%x+)\n[^\n]*\n(.+)$")
				id = key .. "\n\n" .. json
			elseif not string.match(id, "^custom/%x+\n") then
				continue
			end
			local b = it.box or { w = 1, h = 1 }
			local h = if it.text and it.text.th then math.min(b.h, it.text.th) else b.h
			id = with_size(id, b.w, h)
			if turned(it.xf) and not it.text then
				id = (with_turn(id, it.xf, b.w, h))
			end
			local roles = roles_of(id)
			if it.text then roles.mask = true; roles.text = true end
			p.mode = "stretch"
			-- (no still yet, or one drawn for another look: out of date)
			p.labStale = stills[p.src or ""] ~= M.still_sig(id) or nil
			if next(roles) then
				p.inputId = token()
				p.live = "filter/" .. p.inputId .. "/" .. id
				roles.layer = layer
				roles.of = it.id
				p.labInputs = roles
			else
				p.live = id
			end
		end
		local fx = it.fx
		local chain = {}
		for _, e in fx or {} do
			if e.k == "shader" and e.live and #chain < M.MAX_CHAIN then
				table.insert(chain, e)
			end
		end
		if #chain > 0 and it.box and it.box.w >= 1 and it.box.h >= 1 then
			local first = chain[1]
			local id = with_size(first.live, it.box.w, it.box.h)
			local box = table.clone(it.box)
			if turned(it.xf) then
				id, box = with_turn(id, it.xf, it.box.w, it.box.h)
			elseif it.xf then
				box.x, box.y = it.xf.e, it.xf.f
			end
			-- Stacked effects: one output, each step drawn over the one before
			-- ("custom/<k1>+<k2>", values "<json1>|<json2>"; '|' never occurs
			-- in the encoded values).
			local base, json = string.match(id, "^([^\n]+)\n[^\n]*\n(.+)$")
			for k = 2, #chain do
				local key, more = string.match(chain[k].live, "^custom/(%x+)\n[^\n]*\n(.+)$")
				if key and base and #base + #key < 150 then
					base ..= "+" .. key
					json ..= "|" .. more
				end
			end
			if base then id = base .. "\n\n" .. json end
			local roles = roles_of(id)
			roles.content = true
			roles.object = nil
			roles.mask = nil -- (an effect's @sdf follows its rendered content)
			roles.of = it.id
			-- (@object in an effect is the rendered subtree)
			id = string.gsub(id, '"@object"', '"@content"')
			local inputId = token()
			local live = "filter/" .. inputId .. "/" .. id
			local n = it.n or 0
			local synth = {
				id = it.id .. "~fx", p = it.p, t = "frame", box = box, n = 0,
				op = it.op, shape = { k = "rect" }, fxo = it.id, fxs = first.src ~= nil or nil,
				labStale = first.sig ~= M.still_sig(id) or nil,
				fill = { { k = "image", src = first.src or "missing:", mode = "stretch", live = live,
					inputId = inputId, labInputs = roles } },
			}
			table.insert(out, i + n + 1, synth)
			for j = i - 1, 1, -1 do
				local a = out[j]
				if j + (a.n or 0) >= i then
					a.n = (a.n or 0) + 1
				end
			end
			it.fxl = live
			-- (with a still, exports and screenshots draw it in place of the subtree)
			it.fxs = synth.fxs
		end
	end
end

-- ── HTML export (engine/export.luau) ─────────────────────────────────────

-- The scene's items without the shader effects' output layers (`fxo`): a
-- new list, ancestors' subtree counts lowered, sources plain again. The
-- items given are left as they are (the board may hold the same list).
function M.without_outputs(items: { any }): { any }
	local any = false
	for _, it in items do
		if it.fxo ~= nil then
			any = true
			break
		end
	end
	if not any then
		return items
	end
	local before = table.create(#items + 1, 0) -- outputs among items[1..i]
	local count = 0
	for i, it in items do
		if it.fxo ~= nil then count += 1 end
		before[i] = count
	end
	local out = {}
	for i, it in items do
		if it.fxo == nil then
			local n = it.n or 0
			local gone = if n > 0 then before[math.min(i + n, #items)] - before[i] else 0
			if gone > 0 or it.fxl ~= nil or it.fxs ~= nil then
				it = table.clone(it)
				it.n = n - gone
				it.fxl, it.fxs = nil, nil
			end
			table.insert(out, it)
		end
	end
	return out
end

-- Export.html's scene items: lane 23's normalizer (engine/shader_html.luau
-- M.items) when the plugin has it, else the items without the output
-- layers, so a shader effect exports as its plain content and no item
-- without a node reaches the HTML writer.
function M.html_items(items: { any }, opts: any?): { any }
	local ok, helper = pcall(function()
		return require("./shader_html")
	end)
	if ok and type(helper) == "table" and type(helper.items) == "function" then
		return helper.items(items, opts)
	end
	return M.without_outputs(items)
end

-- For the HTML normalizer: an output layer's stored still (`img:<key>`),
-- when it is one for the current look; nil while there is none or it is
-- out of date. (The scene resolves it only when given `images`.)
function M.still_of(output: any): string?
	if type(output) ~= "table" or output.fxo == nil or not output.fxs or output.labStale then
		return nil
	end
	local p = output.fill and output.fill[1]
	local src = p and p.src
	return if type(src) == "string" and string.match(src, "^img:") then src else nil
end

-- engine/scene.luau's effects(): the shader effect entry as the scene keeps it.
function M.scene_effect(e: any, images: any?): any?
	if type(e) ~= "table" or type(e.labKey) ~= "string" then
		return nil
	end
	local live = M.live_id(e.labKey, e, images)
	if not live then
		return nil
	end
	local poster = images and type(e.labStill) == "string" and images[e.labStill]
	if type(poster) ~= "string" then
		return { k = "shader", live = live }
	end
	return { k = "shader", live = live, src = poster, sig = sig_of_url(e.labStill) }
end

-- ── the worker request (engine/stream.luau) ──────────────────────────────

local known = {} -- source and image keys the worker holds (dropped on any failure)

function M.forget(key: any)
	if type(key) == "string" then
		known[key] = nil
	end
end

local function png(s: any): boolean
	return type(s) == "string" and #s <= 3500000 and string.sub(s, 1, 8) == "iVBORw0K"
end

-- The worker job for a live_frame call, its stream key, or a refusal.
function M.request(z: any, args: any, images_get: ((string) -> any)?): (any?, string?, any?)
	local function invalid(msg: string): (nil, nil, any)
		return nil, nil, { error = msg, kind = "invalid" }
	end
	local ids = string.match(args.id or "", "^custom/(%x+[%x%+]*)$")
	if not ids then return invalid("Unknown custom shader") end
	local all = if type(args.uniforms) == "string" then args.uniforms else "{}"
	if #all > 6200 then return invalid("Shader values are too large") end
	-- (stacked effects: "<k1>+<k2>" with values "<json1>|<json2>")
	local keys, jsons = {}, {}
	for k in string.gmatch(ids, "[^%+]+") do table.insert(keys, k) end
	for j in string.gmatch(all, "[^|]+") do table.insert(jsons, j) end
	if #keys > M.MAX_CHAIN or #keys ~= #jsons and not (#keys == 1 and #jsons == 0) then
		return invalid("Unknown custom shader")
	end
	local key = keys[1]
	if not string.match(key, "^%x+$") then return invalid("Unknown custom shader") end
	local src = M.get(key)
	if not src then return invalid("This shader's source is not in this workspace") end
	local json = jsons[1] or "{}"
	if string.sub(json, 1, 1) ~= "{" then return invalid("Shader values are too large") end
	local w = tonumber(string.match(json, '"@w":(%d+)')) or 768
	local h = tonumber(string.match(json, '"@h":(%d+)')) or 432
	local long = math.max(w, h)
	local s = math.min(4, 640 / long)
	local pw = math.clamp(math.floor(w * s + 0.5), 16, 1024)
	local ph = math.clamp(math.floor(h * s + 0.5), 16, 1024)
	local req = {
		kind = "custom", key = key, time = (tonumber(args.time) or 0) % 86400,
		uniforms = json, width = pw, height = ph, still = args.still == true or nil,
		compile = args.compile == true or nil,
	}
	-- (a turned layer: its upright box, at the same scale)
	local bw, bh = tonumber(string.match(json, '"@bw":(%d+)')), tonumber(string.match(json, '"@bh":(%d+)'))
	if bw and bh then
		req.bw = math.clamp(math.floor(bw * s + 0.5), 16, 1536)
		req.bh = math.clamp(math.floor(bh * s + 0.5), 16, 1536)
	end
	local function auto_of(k: string): any?
		local meta = M.meta(k)
		if not meta or #meta.errors > 0 then return nil end
		local auto = { resolution = {}, time = {}, mouse = {}, mipmap = {} }
		for _, u in meta.uniforms do
			if AUTO[u.kind] then table.insert(auto[u.kind], u.name) end
			if u.mipmap then table.insert(auto.mipmap, u.name) end
		end
		return auto
	end
	req.auto = auto_of(key)
	if not req.auto then return invalid("This shader has errors. Open its source to fix them") end
	if #keys > 1 then
		local steps = {}
		for n = 2, #keys do
			local k, j = keys[n], jsons[n]
			if not string.match(k, "^%x+$") or string.sub(j, 1, 1) ~= "{" then return invalid("Unknown custom shader") end
			local text = M.get(k)
			if not text then return invalid("This shader's source is not in this workspace") end
			local auto = auto_of(k)
			if not auto then return invalid("This shader has errors. Open its source to fix them") end
			local step = { key = k, uniforms = j, auto = auto }
			if not known[k] then
				step.source = text
				known[k] = true
			end
			table.insert(steps, step)
		end
		req["then"] = steps
	end
	local stream = "custom/" .. ids .. "\0" .. all .. "\0" .. pw .. "x" .. ph
	if req.compile then stream ..= "\0compile" end
	if req.still then stream ..= "\0still" .. tostring(req.time) end
	if not known[key] then
		req.source = src
		known[key] = true
	end
	if args.inputId ~= nil then
		if type(args.inputId) ~= "string" or #args.inputId > 80 or not string.match(args.inputId, "^[%d%-]+$") then
			return invalid("Invalid paint revision")
		end
		req.inputId = args.inputId
		stream ..= "\0" .. args.inputId
		if type(args.inputs) == "table" then
			local inputs, count = {}, 0
			for _, role in { "object", "background", "content", "mask" } do
				local v = args.inputs[role]
				if v ~= nil then
					if not png(v) then return invalid("Expected a local canvas PNG") end
					inputs[role] = v
					count += 1
				end
			end
			if count > 0 then req.inputs = inputs end
		end
		if args.text == true then req.text = true end
	end
	-- Explicit image textures: the stored picture's bytes, once per worker.
	local images = {}
	for k in string.gmatch(all, '"@img:([%w%-_]+)"') do
		if not known["img:" .. k] and images_get then
			local img = images_get(k)
			if img and type(img.base64) == "string" and #img.base64 <= 3500000 then
				images[k] = img.base64
				known["img:" .. k] = true
			end
		end
	end
	if next(images) then req.images = images end
	return req, stream, nil
end

-- A worker reply for a custom request (engine/stream.luau's complete).
function M.reply(request: any, args: any, reply: any)
	if type(request) ~= "table" or request.kind ~= "custom" then
		return
	end
	if reply.error then
		known[request.key] = nil
		for _, st in (request["then"] or {}) do
			known[st.key] = nil
		end
		local all = request.uniforms or ""
		for _, st in (request["then"] or {}) do
			all ..= "|" .. (st.uniforms or "")
		end
		for k in string.gmatch(all, '"@img:([%w%-_]+)"') do
			known["img:" .. k] = nil
		end
	end
	local list = args.diagnostics
	if type(list) == "table" then
		local out = {}
		for i = 1, math.min(#list, 32) do
			local d = list[i]
			if type(d) == "table" and type(d.message) == "string" then
				table.insert(out, { line = if type(d.line) == "number" then math.floor(d.line) else 0,
					message = string.sub(d.message, 1, 300) })
			end
		end
		reply.diagnostics = out
		if #out > 0 and reply.error then reply.detail = out[1].message end
	end
	if type(args.renderer) == "string" then
		reply.renderer = string.sub(args.renderer, 1, 80)
	end
end

-- ── the file format import and export (engine/design_project.luau) ──────────────────────

-- Wraps the library's shader resolver: an unknown project shader with a
-- valid source becomes a live custom shader.
function M.importer(library: any, files: { [string]: string }): (any, any)
	local function stored(paint: any): string?
		local url = paint and paint.url
		local src = type(url) == "string" and files[url]
		if not src then return nil end
		local key = M.put(src, url)
		return key
	end
	-- (a library match keeps the GPU fast path, unless the project ships its
	-- own, different text under that name: then the project's text wins)
	local function same_as_library(url: string, text: string): boolean
		local ok, rows = pcall(function() return require("../catalog") end)
		if not ok or type(rows) ~= "table" then return false end
		local id = string.match(url, "^lab:(shader/[%w_%-]+)$")
		for _, row in rows do
			if row.id == id and type(row.body) == "string" and string.match(row.body, "^[%w_]+$") then
				local okp, lib = pcall(function() return require("./pack/" .. row.body) end)
				if not okp or type(lib) ~= "string" then return false end
				return (string.gsub(lib, "%s+", "")) == (string.gsub(text, "%s+", ""))
			end
		end
		return false
	end
	local fill = function(name: string, paint: any): string?
		local got = if type(library) == "function" then library(name, paint) else nil
		local text = paint and type(paint.url) == "string" and files[paint.url]
		if got and (not text or same_as_library(got, text)) then return got end
		local key = stored(paint)
		return if key then "lab:custom/" .. key else got
	end
	local effect = function(_name: string, paint: any): string?
		return stored(paint)
	end
	return fill, effect
end

-- Sources referenced by the document's custom layers: url -> text.
function M.sources(doc: any): { [string]: string }
	local out = {}
	local function walk(n: any, depth: number)
		if type(n) ~= "table" or depth > 200 then return end
		local key = M.key_of_fill(n)
		if key and type(n[SavedNames.KEY]) == "table" and type(n[SavedNames.KEY].shader) == "table" and type(n[SavedNames.KEY].shader.url) == "string" then
			out[n[SavedNames.KEY].shader.url] = M.get(key)
		elseif n.type == "shader" and type(n.labKey) == "string" and type(n.url) == "string" then
			out[n.url] = M.get(n.labKey)
		end
		for _, c in n do
			if type(c) == "table" then walk(c, depth + 1) end
		end
	end
	walk(doc, 0)
	return out
end

-- design file JSON written for export: drop the Lab's own keys from shader effects.
function M.strip(data: any)
	local function walk(n: any, depth: number)
		if type(n) ~= "table" or depth > 200 then return end
		if n.type == "shader" then
			n.labKey, n.labStill, n.labTime = nil, nil, nil
		end
		for _, c in n do
			if type(c) == "table" then walk(c, depth + 1) end
		end
	end
	walk(data, 0)
end

-- A neutral 32x18 poster until the worker renders a still (opaque, dark).
M.PLACEHOLDER = "iVBORw0KGgoAAAANSUhEUgAAACAAAAASCAIAAAC1qksFAAAAO0lEQVR42mPU0jJiYGBgZGSEkHAGtbhMNDWdkZGRiaamI3xAI9OhPqCd6ShBNBrJo5E8GsmjkTyMIxkAxusEstwZ4+AAAAAASUVORK5CYII="

return M
