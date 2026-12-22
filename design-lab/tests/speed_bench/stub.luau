--!nonstrict
-- A stand-in for zgx's `ui` and canvas in plain Luau: paths record their
-- commands, canvases either record every command as text (to compare two
-- drawings) or only count them (to time the script side of a draw).
local M = {}

local fmt = string.format
local function num(x)
	return fmt("%.17g", x)
end

local Path = {}
Path.__index = Path
function Path:move(x, y)
	local o = self.ops
	o[#o + 1] = "M" .. num(x) .. "," .. num(y)
	return self
end
function Path:line(x, y)
	local o = self.ops
	o[#o + 1] = "L" .. num(x) .. "," .. num(y)
	return self
end
function Path:cubic(a, b, c, d, e, f)
	local o = self.ops
	o[#o + 1] = "C" .. num(a) .. "," .. num(b) .. "," .. num(c) .. "," .. num(d) .. "," .. num(e) .. "," .. num(f)
	return self
end
function Path:quad(a, b, c, d)
	local o = self.ops
	o[#o + 1] = "Q" .. num(a) .. "," .. num(b) .. "," .. num(c) .. "," .. num(d)
	return self
end
function Path:rect(x, y, w, h, r)
	local o = self.ops
	o[#o + 1] = "R" .. num(x) .. "," .. num(y) .. "," .. num(w) .. "," .. num(h) .. "," .. num(r or 0)
	return self
end
function Path:ellipse(x, y, w, h)
	local o = self.ops
	o[#o + 1] = "E" .. num(x) .. "," .. num(y) .. "," .. num(w) .. "," .. num(h)
	return self
end
function Path:close()
	local o = self.ops
	o[#o + 1] = "Z"
	return self
end

-- Cheap paths for timing: the calls, no text (closer to a Rust call).
local Fast = {}
Fast.__index = Fast
M.path_calls = 0
for _, k in { "move", "line", "cubic", "quad", "rect", "ellipse", "close" } do
	Fast[k] = function(self)
		M.path_calls += 1
		return self
	end
end

M.recording = true
M.timers = {}
M.now = 0

local function enc(v): string
	local t = type(v)
	if t == "number" then
		return num(v)
	elseif t == "string" then
		return v
	elseif t == "boolean" or t == "nil" then
		return tostring(v)
	elseif t == "table" then
		if getmetatable(v) == Path then
			return "path[" .. table.concat(v.ops, " ") .. "]"
		end
		local keys = {}
		for k in v do
			table.insert(keys, tostring(k))
		end
		table.sort(keys)
		local parts = {}
		for _, k in keys do
			local val = v[k]
			if val == nil then
				val = v[tonumber(k)]
			end
			table.insert(parts, k .. "=" .. enc(val))
		end
		return "{" .. table.concat(parts, ",") .. "}"
	end
	return "<" .. t .. ">"
end
M.enc = enc

local function brush(kind)
	return function(...)
		return { kind = kind, args = { ... } }
	end
end

M.ui = {
	path = function()
		if M.recording then
			return setmetatable({ ops = {} }, Path)
		end
		return setmetatable({}, Fast)
	end,
	linear = brush("linear"),
	radial = brush("radial"),
	conic = brush("conic"),
	after = function(ms, f)
		table.insert(M.timers, { at = M.now + ms, f = f })
	end,
	batch = function(f)
		M.batches = (M.batches or 0) + 1
		f()
	end,
	now = function()
		return M.now
	end,
}

-- Runs the timers due by `t` (ms).
function M.advance(t)
	M.now += t
	local again = true
	while again do
		again = false
		for i, tm in M.timers do
			if tm.at <= M.now then
				table.remove(M.timers, i)
				tm.f()
				again = true
				break
			end
		end
	end
end

-- A canvas that writes each command as a line.
function M.recorder()
	local out = {}
	local c = {}
	local function rec(name)
		return function(_self, ...)
			local args = { ... }
			local n = select("#", ...)
			local parts = { name }
			for i = 1, n do
				parts[#parts + 1] = enc(args[i])
			end
			out[#out + 1] = table.concat(parts, " ")
		end
	end
	for _, k in { "fill", "stroke", "rect", "line", "text", "image", "shadow", "clip", "restore", "circle" } do
		c[k] = rec(k)
	end
	function c:measure_text(s, o)
		return #s * ((o and o.size) or 14) * 0.55, (o and o.size or 14) * 1.2
	end
	return c, out
end

-- A canvas that only counts.
function M.counter()
	local n = { total = 0 }
	local c = {}
	for _, k in { "fill", "stroke", "rect", "line", "text", "image", "shadow", "clip", "restore", "circle" } do
		n[k] = 0
		c[k] = function()
			n[k] += 1
			n.total += 1
		end
	end
	function c:measure_text(s, o)
		return #s * ((o and o.size) or 14) * 0.55, (o and o.size or 14) * 1.2
	end
	return c, n
end

return M
