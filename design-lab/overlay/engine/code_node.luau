--!nonstrict
local SavedNames = require("./saved_names")
-- Script nodes: layers drawn by a program, as the format's `script` node.
--
-- A script node is a frame with a `code` record:
--   code = {
--     uri = "scripts/grid.js",   the design asset with the program (code_assets)
--     lang = "js" | "luau",      from the file's extension
--     inputs = { name = value }, set by the person or an agent; "$token" binds a variable
--     source = "…",              the program as it last ran (for files ≤ 64 KiB):
--                                portable when the asset store has no copy
--     params = { {name, type, default, min?, max?, options?} },  from the header
--     key = "…",                 what the children were drawn from
--     error = { title, description, code? },  shown on the node
--     history = { {inputs, at} }, earlier input sets, newest first (≤ 20)
--     ran = { w, h, ms, nodes }
--     held = true,               an imported program not yet run: it runs only
--                                when a person asks (Run in Properties)
--     held_look = { fill, stroke, layout, padding, gap },  the imported
--                                frame's own look, back on Run
--   }
-- Its children are the program's output, locked (rerun replaces them).
-- `refresh(d)` runs inside every commit: a node whose program, size or
-- inputs (with bound variables) changed draws again in the same undo step.
--
-- Programs run with no access to anything but their the script global argument:
-- JavaScript in code_js (the file format semantics: `@schema` required, mulberry32
-- Math.random seeded 0 per run, at most 1000 output nodes), Luau with
-- zeron.eval in an environment of frozen pure libraries.
local JS = require("./code_js")
local Assets = require("./code_assets")
local DesignFile = require("./design_file")
local U = require("./util")

local M = {}

M.MAX_NODES = 1000
M.INLINE_MAX = 65536
M.HISTORY = 20
M.SCHEMA = "2.11"
M.COMMIT_BUDGET_MS = 6000
-- (a service call or resumed task has 2 s of work: a program gets 1.5 s,
-- and drawing awaits before a run once 0.3 s of the slice is spent)
M.LUAU_BUDGET_MS = 1500
M.JS_MS = 1500
M.JS_CELLS = 2000000
M.SLICE_MS = 300

local zeron_ref = nil
function M.bind(z)
	zeron_ref = z
	Assets.bind(z)
end

-- ── the header: @schema and @input, the format's grammar ─────────────────────

local function perr(title, description, code)
	error({ code_error = true, title = title, description = description, code = code }, 0)
end

local TYPES = { number = true, string = true, boolean = true, color = true, ref = true, enum = true }

-- Tokens of an @input line: { kind, value }
-- kinds: name, number, string, hash, "(", ")", ",", ":", "=", true, false, eof
local function input_tokens(s)
	local out, i, n = {}, 1, #s
	while true do
		while i <= n and string.find(string.sub(s, i, i), "%s") do i += 1 end
		if i > n then
			table.insert(out, { kind = "eof", value = "" })
			return out
		end
		local c = string.sub(s, i, i)
		if c == "(" or c == ")" or c == "," or c == ":" or c == "=" then
			table.insert(out, { kind = c, value = c })
			i += 1
		elseif c == '"' then
			local buf = {}
			i += 1
			while i <= n and string.sub(s, i, i) ~= '"' do
				local ch = string.sub(s, i, i)
				if ch == "\\" and i < n then
					i += 1
					ch = string.sub(s, i, i)
					ch = if ch == "n" then "\n" elseif ch == "t" then "\t" else ch
				end
				table.insert(buf, ch)
				i += 1
			end
			if i > n then perr("Unterminated string in @input") end
			i += 1
			table.insert(out, { kind = "string", value = table.concat(buf) })
		elseif c == "#" then
			local h = string.match(s, "^#[%w]*", i)
			i += #h
			table.insert(out, { kind = "hash", value = h })
		elseif c == "-" or c == "." or string.find(c, "%d") then
			local num = string.match(s, "^-?%d*%.?%d*[eE]?[+-]?%d*", i)
			if num == "" or num == "-" or num == "." then perr("Invalid number in @input") end
			i += #num
			table.insert(out, { kind = "number", value = num })
		elseif string.find(c, "[%a_]") then
			local w = string.match(s, "^[%w_]+", i)
			i += #w
			if w == "true" or w == "false" then
				table.insert(out, { kind = w, value = w })
			else
				table.insert(out, { kind = "name", value = w })
			end
		else
			perr("Unexpected character '" .. c .. "' in @input")
		end
	end
end

local function describe(t)
	if t.kind == "eof" then return "end of input" end
	if t.value ~= "" then return "'" .. t.value .. "'" end
	return t.kind
end

local LITERAL = { number = true, string = true, hash = true, name = true, ["true"] = true, ["false"] = true }

-- One @input directive to a parameter.
function M.parse_input(line)
	local toks = input_tokens(line)
	local i = 1
	local function nxt()
		local t = toks[i]
		if t.kind ~= "eof" then i += 1 end
		return t
	end
	local function peek() return toks[i] end
	local name = nxt()
	if name.kind ~= "name" then perr("@input must start with a name, got " .. describe(name)) end
	local label = name.value
	if nxt().kind ~= ":" then perr("@input '" .. label .. "': expected ':'") end
	local ty = nxt()
	if ty.kind ~= "name" then perr("@input '" .. label .. "' is missing a type") end
	local positional, named, named_order = {}, {}, {}
	if peek().kind == "(" then
		nxt()
		if peek().kind == ")" then
			nxt()
		else
			while true do
				local t = nxt()
				if t.kind == "name" and peek().kind == "=" then
					nxt()
					local v = nxt()
					if not LITERAL[v.kind] then perr("@input '" .. label .. "' arg '" .. t.value .. "' must be a literal, got " .. describe(v)) end
					named[t.value] = v
					table.insert(named_order, t.value)
				else
					if not LITERAL[t.kind] then perr("@input '" .. label .. "' arg must be a literal, got " .. describe(t)) end
					table.insert(positional, t)
				end
				if peek().kind == "," then nxt() else break end
			end
			if nxt().kind ~= ")" then perr("@input '" .. label .. "' arg list: expected ')'") end
		end
	end
	local default = nil
	if peek().kind == "=" then
		nxt()
		default = nxt()
	end
	if peek().kind ~= "eof" then perr("@input '" .. label .. "' has unexpected trailing token " .. describe(peek())) end
	local kind = ty.value
	if not TYPES[kind] then perr("Invalid @input type '" .. kind .. "'. Must be one of: number, string, boolean, color, ref, enum") end
	local function no_args()
		if #positional > 0 or #named_order > 0 then perr("@input '" .. label .. "' of type '" .. kind .. "' does not accept arguments") end
	end
	if kind == "number" then
		if #positional > 0 then perr("@input number '" .. label .. "' does not accept positional arguments") end
		local p = { name = label, type = "number", default = 0 }
		for _, k in named_order do
			if k ~= "min" and k ~= "max" and k ~= "step" then perr("@input number '" .. label .. "' has unknown arg '" .. k .. "'. Valid args: min, max") end
			if named[k].kind ~= "number" then perr("@input number '" .. label .. "' arg '" .. k .. "' must be a number") end
			p[k] = tonumber(named[k].value)
		end
		if default then
			if default.kind ~= "number" then perr("@input '" .. label .. "' default must be a number, got " .. describe(default)) end
			p.default = tonumber(default.value)
		end
		return p
	elseif kind == "string" then
		no_args()
		if default and default.kind ~= "string" then perr("@input '" .. label .. "' string default must be a quoted string, got " .. describe(default)) end
		return { name = label, type = "string", default = if default then default.value else "" }
	elseif kind == "boolean" then
		no_args()
		local v = false
		if default then
			if default.kind == "true" then v = true elseif default.kind == "false" then v = false
			else perr("@input '" .. label .. "' default must be 'true' or 'false', got " .. describe(default)) end
		end
		return { name = label, type = "boolean", default = v }
	elseif kind == "color" then
		no_args()
		if default and default.kind ~= "hash" and default.kind ~= "string" then perr("@input '" .. label .. "' color default must be a hex literal like #RRGGBB, got " .. describe(default)) end
		return { name = label, type = "color", default = if default then default.value else "#000000" }
	elseif kind == "ref" then
		no_args()
		if default and default.kind ~= "string" and default.kind ~= "name" then perr("@input '" .. label .. "' ref default must be an identifier or quoted string") end
		return { name = label, type = "ref", default = if default then default.value else "" }
	end
	-- enum
	if #named_order > 0 then perr("@input enum '" .. label .. "' does not accept named arguments") end
	if #positional == 0 then perr("@input enum '" .. label .. "' must specify at least one option") end
	local options = {}
	for _, t in positional do
		if t.kind ~= "string" then perr("@input enum '" .. label .. "' option must be a quoted string, got " .. describe(t)) end
		table.insert(options, t.value)
	end
	local v = options[1]
	if default then
		if default.kind ~= "string" then perr("@input '" .. label .. "' enum default must be a quoted string") end
		if not table.find(options, default.value) then perr("@input enum '" .. label .. "' default '" .. default.value .. "' is not one of the options") end
		v = default.value
	end
	return { name = label, type = "enum", default = v, options = options }
end

-- The directive lines of a program's doc comments.
local function directive_lines(source, lang)
	local lines = {}
	if lang == "luau" then
		local pos = 1
		while true do
			local s, e, eq = string.find(source, "%-%-%[(=*)%[", pos)
			if not s then break end
			local close = "]" .. eq .. "]"
			local f = string.find(source, close, e + 1, true)
			if not f then break end
			for line in string.gmatch(string.sub(source, e + 1, f - 1), "[^\n]+") do table.insert(lines, line) end
			pos = f + #close
		end
		for line in string.gmatch(source, "[^\n]+") do
			local text = string.match(line, "^%s*%-%-%-?%s*(@.*)$")
			if text then table.insert(lines, text) end
		end
	else
		local pos = 1
		while true do
			local s, e = string.find(source, "/**", pos, true)
			if not s then break end
			local f = string.find(source, "*/", e + 1, true)
			if not f then break end
			for line in string.gmatch(string.sub(source, e + 1, f - 1), "[^\n]+") do table.insert(lines, line) end
			pos = f + 2
		end
	end
	return lines
end

-- { schema, params = { … } } or raises a code error.
function M.header(source, lang)
	local out = { params = {} }
	local seen = {}
	for _, raw in directive_lines(source, lang) do
		local line = string.gsub(string.gsub(raw, "^%s*%*%s?", ""), "^%s+", "")
		line = string.gsub(line, "%s+$", "")
		local key, rest = string.match(line, "^@(%w+)%s*(.*)$")
		if key == "schema" then
			out.schema = rest
		elseif key == "input" then
			local p = M.parse_input(rest)
			if seen[p.name] then
				out.params[seen[p.name]] = p
			else
				table.insert(out.params, p)
				seen[p.name] = #out.params
			end
		end
	end
	if not out.schema then
		if lang == "luau" then
			out.schema = M.SCHEMA
		else
			perr("Missing @schema version tag", "Add /** @schema " .. M.SCHEMA .. " */ to the top of the script.")
		end
	end
	return out
end

-- ── inputs ────────────────────────────────────────────────────────────

local function parse_float(v)
	if type(v) == "number" then return v end
	local s = string.match(tostring(v), "^%s*([+-]?%d*%.?%d+[eE]?[+-]?%d*)")
	return (s and tonumber(s)) or (0 / 0)
end

-- A "$name" bound to one of the design's variables (tokens).
local function resolver(doc)
	local toks = nil
	return function(v)
		if type(v) ~= "string" or string.sub(v, 1, 1) ~= "$" or #v < 2 then return v, nil end
		local name = string.sub(v, 2)
		if not toks then
			local ok, Vars = pcall(function() return require("./vars") end)
			toks = if ok and doc then Vars.tokens(doc) else {}
		end
		if toks[name] then
			local ok, Vars = pcall(function() return require("./vars") end)
			if ok then
				local okr, value = pcall(Vars.read, toks, {}, name, nil)
				if okr and value ~= nil then return value, name end
			end
		end
		return v, nil
	end
end
M.resolver = resolver

-- The values a run gets: every declared parameter, as the format's runner.
function M.values(params, inputs, resolve)
	local out = {}
	local bound = {}
	inputs = if type(inputs) == "table" then inputs else {}
	for _, p in params do
		local v = inputs[p.name]
		if v == nil or U.is_null(v) then v = p.default end
		if resolve then
			local r, name = resolve(v)
			if name then bound[p.name] = name end
			v = r
		end
		if p.type == "number" then
			local n = parse_float(v)
			if n ~= n then n = p.min or 0 end
			if p.min and n < p.min then n = p.min end
			if p.max and n > p.max then n = p.max end
			v = n
		elseif p.type == "enum" then
			if not table.find(p.options, v) then
				perr("Invalid input value", "Value '" .. tostring(v) .. "' is not allowed for input '" .. p.name .. "'. Must be one of: " .. table.concat(p.options, ", "))
			end
		end
		out[p.name] = v
	end
	return out, bound
end

-- ── running ───────────────────────────────────────────────────────────

local function excerpt(source, line)
	if type(line) ~= "number" or line < 1 then return nil end
	local lines = {}
	for l in string.gmatch(source .. "\n", "([^\n]*)\n") do table.insert(lines, l) end
	if line > #lines then return nil end
	local out = {}
	for i = math.max(1, line - 2), math.min(#lines, line + 2) do
		table.insert(out, (if i == line then ">" else " ") .. " " .. i .. ": " .. string.sub(lines[i], 1, 160))
	end
	return table.concat(out, "\n")
end
M.excerpt = excerpt

-- Plain data from a Luau script's result: tables of strings, numbers,
-- booleans; no functions, cycles or metatables.
local function plain(v, depth, seen)
	local t = type(v)
	if t == "string" or t == "boolean" then return v end
	if t == "number" then
		if v ~= v or v == math.huge or v == -math.huge then return nil end
		return v
	end
	if t ~= "table" then return nil end
	if depth > 64 then perr("Script runtime error", "Output nesting is too deep") end
	if seen[v] then perr("Script runtime error", "Output contains a cycle") end
	seen[v] = true
	local out = {}
	for k, x in v do
		if type(k) == "string" or type(k) == "number" then
			out[k] = plain(x, depth + 1, seen)
		end
	end
	seen[v] = nil
	return out
end

local function mulberry()
	local state = 0
	local function imul(a, b)
		local lo = (bit32.band(a, 0xFFFF) * b) % 4294967296
		local hi = (bit32.rshift(a, 16) * bit32.band(b, 0xFFFF) * 65536) % 4294967296
		return (lo + hi) % 4294967296
	end
	return function(m, n)
		state = (state + 0x6D2B79F5) % 4294967296
		local t = imul(bit32.bxor(state, bit32.rshift(state, 15)), bit32.bor(1, state))
		t = bit32.bxor((t + imul(bit32.bxor(t, bit32.rshift(t, 7)), bit32.bor(61, t))) % 4294967296, t)
		local r = bit32.bxor(t, bit32.rshift(t, 14)) / 4294967296
		if m == nil then return r end
		if n == nil then return 1 + math.floor(r * m) end
		return m + math.floor(r * (n - m + 1))
	end
end

local FROZEN = nil
local function frozen_libs()
	if FROZEN then return FROZEN end
	FROZEN = {}
	for name, lib in { string = string, table = table, utf8 = utf8, bit32 = bit32 } do
		FROZEN[name] = table.freeze(table.clone(lib))
	end
	return FROZEN
end

local function eval_luau(source, env, budget)
	local z = zeron_ref
	if z and z.eval then
		return z.eval(source, { name = "script", env = env, budget_ms = budget })
	end
	if M.test_eval then
		return M.test_eval(source, env, budget)
	end
	error({ code_error = true, title = "Luau scripts need the Design Lab service" }, 0)
end

local function run_luau(source, w, h, values)
	local libs = frozen_libs()
	local math_ = table.clone(math)
	math_.random = mulberry()
	math_.randomseed = function() end
	local logs = {}
	local env = {
		[SavedNames.SCRIPT_GLOBAL] = table.freeze({ width = w, height = h, input = table.freeze(table.clone(values)) }),
		math = table.freeze(math_),
		string = libs.string, table = libs.table, utf8 = libs.utf8, bit32 = libs.bit32,
		pairs = pairs, ipairs = ipairs, next = next, select = select, tonumber = tonumber, tostring = tostring,
		type = type, typeof = typeof, unpack = table.unpack, error = error, assert = assert, pcall = pcall,
		rawequal = rawequal, rawget = rawget, rawlen = rawlen, setmetatable = setmetatable,
		print = function(...)
			if #logs < 200 then
				local parts = {}
				for i = 1, select("#", ...) do parts[i] = tostring((select(i, ...))) end
				table.insert(logs, { level = "log", text = string.sub(table.concat(parts, " "), 1, 2000) })
			end
		end,
	}
	local ran = table.pack(eval_luau(source, env, M.LUAU_BUDGET_MS))
	if not ran[1] then
		local msg = tostring(ran[2])
		local line = tonumber(string.match(msg, "^[^:]*:(%d+):"))
		msg = string.gsub(msg, "^[^:]*:%d+: ", "")
		local timed = string.find(msg, "budget", 1, true) ~= nil
		perr(if timed then "Script ran too long" else "Script runtime error", msg, excerpt(source, line))
	end
	return plain(ran[2], 0, {}), logs
end

local function run_js(source, w, h, values)
	local ok, result, info = JS.run(source, { [SavedNames.SCRIPT_GLOBAL] = { width = w, height = h, input = values } }, { ms = M.JS_MS, cells = M.JS_CELLS })
	if not ok then
		local title = if result.syntax then "Script compile error" elseif result.limit then "Script stopped" else "Script runtime error"
		perr(title, result.name .. ": " .. result.message, excerpt(source, result.line))
	end
	if result == JS.UNDEF then
		perr("Script runtime error", "Script must return an array of nodes. Add a 'return [...]' statement at the end of your script.")
	end
	return JS.to_luau(result), info.logs
end

-- the format's checks on a program's output: a list; at most 1000 nodes; no
-- reusable or connection nodes; ids dropped.
local function check_output(nodes)
	if type(nodes) ~= "table" or (next(nodes) ~= nil and nodes[1] == nil) then
		perr("Invalid script output", "Script must return an array of nodes.")
	end
	local count = 0
	local function walk(n)
		if type(n) ~= "table" or n == JS.NULL then
			perr("Invalid script output", "Each node is an object with a type.")
		end
		count += 1
		if count > M.MAX_NODES then perr("Too many nodes", "Script output cannot exceed " .. M.MAX_NODES .. " nodes.") end
		if n.reusable then perr("Invalid script output", "Reusable nodes are not supported in script outputs.") end
		if n.type == "connection" then perr("Invalid script output", "Connection nodes are not supported in script outputs.") end
		if n.type == "script" then perr("Invalid script output", "Script nodes cannot output other script nodes.") end
		if type(n.type) ~= "string" then perr("Invalid script output", "Node " .. count .. " has no type.") end
		n.id = nil
		for k, v in n do
			if v == JS.NULL then n[k] = nil end
		end
		if n.children ~= nil then
			if type(n.children) ~= "table" then perr("Invalid script output", "children must be a list") end
			for i, c in n.children do
				if c == JS.NULL then n.children[i] = nil else walk(c) end
			end
		end
	end
	for i, n in nodes do
		if n == JS.NULL then
			nodes[i] = nil
		else
			walk(n)
		end
	end
	local list = {}
	for _, n in nodes do table.insert(list, n) end
	return list, count
end

local function lang_of(uri, fallback)
	if type(uri) == "string" and string.match(uri, "%.luau$") then return "luau" end
	if type(uri) == "string" and string.match(uri, "%.m?js$") then return "js" end
	return fallback or "js"
end
M.lang_of = lang_of

-- Runs a program. Returns { nodes, params, schema, logs, ms, count } or
-- raises a code error { title, description, code }.
function M.execute(source, lang, w, h, inputs, resolve)
	local t0 = os.clock()
	local head = M.header(source, lang)
	local values, bound = M.values(head.params, inputs, resolve)
	local raw, logs
	if lang == "luau" then
		raw, logs = run_luau(source, w, h, values)
	else
		raw, logs = run_js(source, w, h, values)
	end
	local nodes, count = check_output(raw)
	return { nodes = nodes, count = count, params = head.params, schema = head.schema, logs = logs, bound = bound, values = values, ms = math.floor((os.clock() - t0) * 1000) }
end

-- The same as execute, never raising: (result) or (nil, error).
function M.try(source, lang, w, h, inputs, resolve)
	local ok, r = pcall(M.execute, source, lang, w, h, inputs, resolve)
	if ok then return r, nil end
	if type(r) == "table" and r.code_error then
		return nil, { title = r.title, description = r.description, code = r.code }
	end
	if type(r) == "table" and r.asset_error then
		return nil, { title = "Script not found", description = r.asset_error }
	end
	return nil, { title = "An internal error occurred", description = (string.gsub(tostring(r), "^[^:]*:%d+: ", "")) }
end

-- ── nodes ─────────────────────────────────────────────────────────────

local function strip(n)
	if type(n) ~= "table" then return end
	n[DesignFile.STASH] = nil
	n.locked = true
	for _, c in (if type(n.children) == "table" then n.children else {}) do strip(c) end
end

-- the file format output as the frame's children: converted, ids "<frame id>-<n>".
function M.children(fid, nodes)
	if #nodes == 0 then return {}, {} end
	local design, warnings = DesignFile.fromDesignFile(U.deep_copy(nodes), { seed = "code:" .. fid })
	if not design then return {}, warnings or {} end
	local kids = U.list(design.children)
	local n = 0
	local function renumber(node)
		n += 1
		node.id = fid .. "-" .. n
		for _, c in (if type(node.children) == "table" then node.children else {}) do renumber(c) end
	end
	for _, k in kids do
		strip(k)
		renumber(k)
	end
	return kids, warnings or {}
end

-- The error card a failing node shows.
function M.error_children(fid, err, w, h)
	local kids = {
		{ id = fid .. "-e2", type = "text", name = "Title", content = err.title or "Script error", fontSize = 13, fontWeight = "600", fill = "#B91C1C", width = "fill_container", textGrowth = "fixed-width", locked = true },
	}
	if err.description and err.description ~= "" then
		table.insert(kids, { id = fid .. "-e3", type = "text", name = "Message", content = string.sub(err.description, 1, 600), fontSize = 12, lineHeight = 1.35, fill = "#7F1D1D", width = "fill_container", textGrowth = "fixed-width", locked = true })
	end
	if err.code and err.code ~= "" then
		table.insert(kids, { id = fid .. "-e4", type = "text", name = "Source", content = string.sub(err.code, 1, 900), fontSize = 11, lineHeight = 1.4, fontFamily = "Geist Mono", fill = "#991B1B", width = "fill_container", textGrowth = "fixed-width", locked = true })
	end
	return {
		{
			id = fid .. "-e1", type = "frame", name = "Script error", x = 0, y = 0, width = math.max(w, 1), height = math.max(h, 1),
			layout = "vertical", padding = 12, gap = 6, fill = "#FEF2F2", clip = true, locked = true,
			stroke = { fill = "#F87171", thickness = 1, align = "inside" },
			children = kids,
		},
	}
end

-- A stable short digest (FNV-1a over 2 lanes, hex).
local digests, digest_order = {}, {}
local function digest(s)
	local hit = digests[s]
	if hit then return hit end
	local a, b = 2166136261, 5381
	for i = 1, #s do
		local c = string.byte(s, i)
		a = (bit32.bxor(a, c) * 16777619) % 4294967296
		b = (b * 33 + c) % 4294967296
	end
	local d = string.format("%08x%08x%d", a, b, #s)
	if #s > 256 then
		digests[s] = d
		table.insert(digest_order, s)
		if #digest_order > 64 then digests[table.remove(digest_order, 1)] = nil end
	end
	return d
end
M.digest = digest

local function encode(v)
	local t = type(v)
	if t == "table" then
		if U.is_null(v) then return "null" end
		local keys = {}
		for k in v do table.insert(keys, tostring(k)) end
		table.sort(keys)
		local parts = {}
		for _, k in keys do
			local x = v[k]
			if x == nil then x = v[tonumber(k)] end
			table.insert(parts, k .. "=" .. encode(x))
		end
		return "{" .. table.concat(parts, ",") .. "}"
	elseif t == "number" then
		return string.format("%.17g", v)
	end
	return t .. ":" .. tostring(v)
end
M.encode = encode

-- The size a script node draws at.
function M.size_of(node)
	local c = node.code or {}
	local ran = c.ran or {}
	local w = if type(node.width) == "number" then node.width else (ran.w or 400)
	local h = if type(node.height) == "number" then node.height else (ran.h or 300)
	return math.clamp(w, 1, 16384), math.clamp(h, 1, 16384)
end

-- The program a node runs: (source, version) from the asset store or the
-- inline copy.
function M.source_of(did, code)
	if did and type(code.uri) == "string" and code.uri ~= "" then
		local text, v = Assets.try_read(did, code.uri)
		if text then return text, v end
	end
	if type(code.source) == "string" then return code.source, nil end
	return nil, nil
end

-- Draws node `n` (a frame with `code`) now. `force` reruns with the same key.
-- Returns true when the node changed.
function M.render(did, n, doc, force)
	local c = n.code
	if type(c) ~= "table" then return false end
	local w, h = M.size_of(n)
	local source = M.source_of(did, c)
	local lang = c.lang or lang_of(c.uri)
	local resolve = resolver(doc)
	-- the key: program, size and inputs as resolved (a bound variable that
	-- changes draws again)
	local resolved = {}
	for k, v in (if type(c.inputs) == "table" then c.inputs else {}) do
		resolved[k] = (resolve(v))
	end
	local key = digest(table.concat({ lang, source and digest(source) or "none", encode(w), encode(h), encode(resolved), M.SCHEMA }, "|"))
	-- Only an approved program runs (code_assets: the person ran or wrote
	-- it, it is bundled, or an agent authored it). Anything else — an
	-- import, a paste, a file another tool replaced — is drawn held: its
	-- header is read for Properties, its text kept for review, nothing runs.
	local sha = if source then Assets.sha256(source) else nil
	if did ~= nil and sha and Assets.trust(did, sha) ~= "approved" then
		if c.held and c.review == sha and c.key == nil then return false end
		c.held = true
		c.review = sha
		c.lang = lang
		c.key = nil
		c.source = if #source <= M.INLINE_MAX then source else nil
		local okh, head = pcall(M.header, source, lang)
		c.params = if okh then head.params else c.params
		pcall(Assets.note_held, did, sha)
		return true
	end
	if c.held then
		M.release(n)
	end
	c.review = nil
	if not force and c.key == key and n.children ~= nil then return false end
	if source and M.before_run then M.before_run() end
	local result, err
	if not source then
		err = { title = "Script not found", description = "No file at " .. tostring(c.uri or "(no path)") .. ". Write it with WriteAsset or pick another file." }
	else
		result, err = M.try(source, lang, w, h, c.inputs, resolve)
	end
	c.lang = lang
	c.key = key
	if source and #source <= M.INLINE_MAX then c.source = source end
	if result then
		local kids, warnings = M.children(n.id, result.nodes)
		n.children = kids
		c.error = nil
		c.params = result.params
		c.schema = result.schema
		c.bound = if next(result.bound) then result.bound else nil
		c.logs = if #result.logs > 0 then { table.unpack(result.logs, 1, math.min(#result.logs, 20)) } else nil
		c.warnings = if #warnings > 0 then { table.unpack(warnings, 1, math.min(#warnings, 5)) } else nil
		c.ran = { w = w, h = h, ms = result.ms, nodes = result.count }
	else
		n.children = M.error_children(n.id, err, w, h)
		c.error = err
		c.ran = { w = w, h = h, ms = 0, nodes = 0 }
		-- keep the parameters the header still declares
		if source then
			local okh, head = pcall(M.header, source, lang)
			if okh then c.params = head.params end
		end
	end
	if n.layout == nil then n.layout = "none" end
	return true
end

local function walk(list, f, depth)
	if depth > 64 then return end
	for _, n in (if type(list) == "table" then list else {}) do
		if type(n) == "table" then
			if type(n.code) == "table" then
				f(n)
			elseif n.children then
				walk(n.children, f, depth + 1)
			end
		end
	end
end
M.walk = function(doc, f) walk(doc.children, f, 0) end

-- Every script node of a held design that needs drawing, inside a commit.
-- Before a program runs, once 0.3 s of this task's 2 s slice is spent, it
-- awaits (waiting costs nothing): a run gets a fresh slice.
function M.refresh(d)
	local deadline = os.clock() + M.COMMIT_BUDGET_MS / 1000
	local changed = 0
	local slice = os.clock()
	local z = zeron_ref
	M.before_run = function()
		if z and z.sleep and os.clock() - slice > M.SLICE_MS / 1000 then
			pcall(function() z.sleep(0):await() end)
			slice = os.clock()
		end
	end
	walk(d.doc.children, function(n)
		if os.clock() > deadline then
			n.code.stale = true
			return
		end
		local ok, did_change = pcall(M.render, d.did, n, d.doc, n.code.stale == true)
		if ok and did_change then changed += 1 end
		if ok then n.code.stale = nil end
	end, 0)
	M.before_run = nil
	return changed
end

-- (lab-perf/edit) The roots of a commit that may hold a script node: those
-- whose JSON (`roots`, id -> text, as Designs.commit's parts) names a "code"
-- key, and any without JSON. A plain substring search in C over text the
-- commit made anyway, instead of a Luau walk of every node; a root that
-- merely mentions "code" is walked and finds nothing.
M.MARK = "\"code\""
function M.script_roots(children, roots): { any }?
	local out = nil
	for _, n in (if type(children) == "table" then children else {}) do
		if type(n) == "table" then
			local s = roots and roots[n.id]
			if type(s) ~= "string" or string.find(s, M.MARK, 1, true) then
				out = out or {}
				table.insert(out, n)
			end
		end
	end
	return out
end

-- Designs.commit's refresh: as M.refresh, but only over the roots that hold
-- a script node (none: nothing at all), inside the same undo step. A root
-- whose script node drew again is encoded once more (`encode(n)` -> text)
-- into `after.roots` and `d.json`. Never yields: the Design's lock is held,
-- and a program's run has its own budget.
function M.refresh_roots(d, after, encode)
	local hits = M.script_roots(d.doc.children, after and after.roots)
	if not hits then
		return 0
	end
	local deadline = os.clock() + M.COMMIT_BUDGET_MS / 1000
	local changed = 0
	for _, root in hits do
		local mine = 0
		walk({ root }, function(n)
			if os.clock() > deadline then
				n.code.stale = true
				mine += 1
				return
			end
			local ok, did_change = pcall(M.render, d.did, n, d.doc, n.code.stale == true)
			if ok and did_change then mine += 1 end
			if ok and n.code.stale then
				n.code.stale = nil
				mine += 1
			end
		end, 0)
		if mine > 0 then
			changed += mine
			if after and after.roots and encode and type(root.id) == "string" then
				local s = encode(root)
				after.roots[root.id] = s
				if type(d.json) == "table" then
					d.json[root.id] = s
				end
			end
		end
	end
	return changed
end

-- The ids of nodes that run `path` in a doc.
function M.users(doc, path)
	local out = {}
	walk(doc.children, function(n)
		if n.code.uri == path then table.insert(out, n.id) end
	end, 0)
	return out
end

-- ── making and converting ─────────────────────────────────────────────

local COMMON = { "x", "y", "width", "height", "name", "enabled", "opacity", "rotation", "flipX", "flipY", "layoutPosition", "clip", "effect", "theme", "metadata", "cornerRadius" }
-- Keys held in Zeron exactly as the reference editor spells them: absent in Zeron means removed.
local REMOVABLE = { name = true, cornerRadius = true, clip = true }

-- A new script node (a Vu frame) running `uri` with `inputs`.
function M.new_node(id, o)
	local n = { id = id, type = "frame", name = o.name or "Script", layout = "none", clip = if o.clip == nil then true else o.clip }
	n.x, n.y = o.x or 0, o.y or 0
	n.width, n.height = o.width or 400, o.height or 300
	n.code = { uri = o.uri, lang = o.lang or lang_of(o.uri), inputs = U.deep_copy(o.inputs or {}) }
	if type(o.source) == "string" and #o.source <= M.INLINE_MAX then n.code.source = o.source end
	return n
end

-- A file format `script` node as the frame Vu keeps (import, Insert).
function M.from_design_file(n, id)
	local out = M.new_node(id or n.id, { uri = n.scriptUri, inputs = if type(n.inputs) == "table" then n.inputs else {}, name = n.name, width = n.width, height = n.height, x = n.x, y = n.y })
	for _, k in COMMON do
		if n[k] ~= nil and out[k] == nil then out[k] = U.deep_copy(n[k]) end
	end
	if type(n.width) ~= "number" then out.width = 400 end
	if type(n.height) ~= "number" then out.height = 300 end
	return out
end

-- The importer's card draws with these, keys the format's script node never takes
-- from the frame (export keeps the file's): the file's own come back on Run.
local CARD_LOOK = { "fill", "stroke", "layout", "padding", "gap" }

-- The `code` record of a file script node met by the importer: held (an
-- imported file never runs by itself). The node keeps the file's own name:
-- the importer's label (the type) is display only, never a stored attribute.
function M.design_file_code(n, out)
	if type(out) == "table" then out.name = U.deep_copy(n.name) end
	local look = {}
	for _, k in CARD_LOOK do
		look[k] = U.deep_copy(n[k])
	end
	return {
		uri = Assets.check_path(n.scriptUri) or n.scriptUri,
		lang = lang_of(n.scriptUri),
		inputs = if type(n.inputs) == "table" then U.deep_copy(n.inputs) else {},
		held = true,
		held_look = look,
	}
end

-- After the importer drew its inert card on `out`. The keys the reference editor writes back
-- from the node (name, cornerRadius, clip) stay exactly the file's: the
-- card's radius 8 and clip are display defaults, never stored attributes, so
-- whatever the node holds later (the file's value, a person's edit even to 8,
-- "script" or true, or nothing after a removal) is what goes back to the file format.
-- The card's labels sit in one generated, locked frame `made` by the
-- importer, which keeps them inside the node without a stored clip.
function M.design_file_card(n, out, made)
	local c = type(out) == "table" and out.code
	if type(c) ~= "table" then return end
	out.name, out.cornerRadius, out.clip = U.deep_copy(n.name), U.deep_copy(n.cornerRadius), U.deep_copy(n.clip)
	if type(made) == "function" and type(out.children) == "table" and #out.children > 0 then
		local box = {
			type = "frame", width = "fill_container", height = "fill_container", clip = true, locked = true,
			layout = out.layout or "none", padding = out.padding, gap = out.gap, children = out.children,
		}
		out.layout, out.padding, out.gap = "vertical", nil, nil
		out.children = { made("card", box) }
	end
end

-- A person ran a held node: it draws from now on, with the file's own look.
-- The keys the reference editor takes from the node stay as they are (the file's or the
-- person's).
function M.release(n)
	local c = n.code
	if type(c) ~= "table" or not c.held then return false end
	c.held = nil
	c.review = nil
	if type(c.inert) == "table" then
		-- (records from before held_look: the look the import drew on the node)
		local inert = c.inert
		c.inert = nil
		for _, k in { "fill", "stroke", "padding", "gap", "cornerRadius" } do
			n[k] = U.deep_copy(inert[k])
		end
		n.layout = if inert.layout == nil then "none" else inert.layout
	else
		local look = if type(c.held_look) == "table" then c.held_look else {}
		c.held_look = nil
		for _, k in CARD_LOOK do
			n[k] = U.deep_copy(look[k])
		end
		if n.layout == nil then n.layout = "none" end
	end
	n.children = nil
	c.key = nil
	return true
end

-- A goodie's design made from the library: its editable file, approved.
function M.library_assets(did, name, source)
	Assets.write(did, "scripts/" .. name .. ".js", source, -1)
	Assets.approve(did, Assets.sha256(source), "library")
end

-- A bundled goodie as a new design: one live script node, already drawn.
function M.library_doc(title, name, source)
	local node = M.new_node("script", { uri = "scripts/" .. name .. ".js", source = source, name = title, width = 720, height = 420 })
	M.render(nil, node, { children = { node } }, true)
	return { version = "1.0", children = { node } }
end

-- Back to the file format: a `script` node with the frame's place and inputs; the
-- imported original's other keys survive.
function M.to_design_file(vn, design_file_id, stash)
	local c = vn.code
	local orig = if type(stash) == "table" and type(stash.node) == "table" and stash.node.type == "script" then stash.node else nil
	local base = if orig then U.deep_copy(orig) else {}
	-- the node holds only stored attributes (the card's look is a child), so
	-- what it has is what the file gets
	for _, k in COMMON do
		if vn[k] ~= nil then
			base[k] = U.deep_copy(vn[k])
		elseif REMOVABLE[k] then
			-- taken off in Zeron: gone from the file too
			base[k] = nil
		end
	end
	base.type = "script"
	base.id = design_file_id
	-- (the imported spelling when it names the same file: ./scripts/x.js)
	if not (type(base.scriptUri) == "string" and Assets.check_path(base.scriptUri) == c.uri) then
		base.scriptUri = c.uri
	end
	base.inputs = if type(c.inputs) == "table" and next(c.inputs) ~= nil then U.deep_copy(c.inputs) else nil
	base.children = nil
	base.layout = nil
	return base
end

-- "Convert to layers": the generated layers as an ordinary editable frame.
-- The generator stays as `codeFrom` (uri, lang, inputs, source, history),
-- so the node can be made live again.
function M.detach(n, new_id)
	local c = n.code
	local copy = U.deep_copy(n)
	copy.code = nil
	copy.codeFrom = { uri = c.uri, lang = c.lang, inputs = U.deep_copy(c.inputs or {}), source = c.source, history = c.history, at = os.time() }
	local function unlock(x, top)
		x.locked = nil
		if new_id and not top then x.id = new_id() end
		for _, k in (if type(x.children) == "table" then x.children else {}) do unlock(k, false) end
	end
	if c.error then copy.children = nil end
	unlock(copy, true)
	return copy
end

-- A detached frame made live again: its generated layers replaced.
function M.restore(n)
	local from = n.codeFrom
	if type(from) ~= "table" then return false end
	n.code = { uri = from.uri, lang = from.lang, inputs = U.deep_copy(from.inputs or {}), source = from.source, history = from.history }
	n.codeFrom = nil
	n.children = nil
	return true
end

-- New inputs, remembering the set they replace.
function M.set_inputs(c, inputs, replace)
	local old = U.deep_copy(c.inputs or {})
	local new = if replace then {} else U.deep_copy(c.inputs or {})
	for k, v in (inputs or {}) do
		if U.is_null(v) then new[k] = nil else new[k] = U.deep_copy(v) end
	end
	if encode(old) == encode(new) then return false end
	c.history = c.history or {}
	table.insert(c.history, 1, { inputs = old, at = os.time() })
	while #c.history > M.HISTORY do table.remove(c.history) end
	c.inputs = new
	return true
end

return M
