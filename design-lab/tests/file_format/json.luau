--!nonstrict
-- A small JSON codec for the format tests (the Luau CLI has no zeron.json).
-- decode: null becomes nil (as zeron.json drops it). encode: keys sorted,
-- so equal tables encode the same; an empty table is "{}".

local M = {}

function M.decode(s: string): any
	local i = 1
	local n = #s
	local function ws()
		i = string.find(s, "[^ \t\r\n]", i) or n + 1
	end
	local value
	local function err(msg)
		error(`json: {msg} at {i}`, 0)
	end
	local function str(): string
		i += 1
		local out = {}
		while true do
			local j = string.find(s, '["\\]', i)
			if not j then
				err("unterminated string")
			end
			table.insert(out, string.sub(s, i, j - 1))
			local c = string.sub(s, j, j)
			if c == '"' then
				i = j + 1
				break
			end
			local e = string.sub(s, j + 1, j + 1)
			if e == "u" then
				local cp = tonumber(string.sub(s, j + 2, j + 5), 16) or 63
				local k = j + 6
				if cp >= 0xD800 and cp <= 0xDBFF and string.sub(s, k, k + 1) == "\\u" then
					local lo = tonumber(string.sub(s, k + 2, k + 5), 16) or 0
					cp = 0x10000 + (cp - 0xD800) * 0x400 + (lo - 0xDC00)
					k += 6
				end
				table.insert(out, utf8.char(cp))
				i = k
			else
				local map = { b = "\b", f = "\f", n = "\n", r = "\r", t = "\t" }
				table.insert(out, map[e] or e)
				i = j + 2
			end
		end
		return table.concat(out)
	end
	function value(): any
		ws()
		local c = string.sub(s, i, i)
		if c == "{" then
			i += 1
			local t = {}
			ws()
			if string.sub(s, i, i) == "}" then
				i += 1
				return t
			end
			while true do
				ws()
				if string.sub(s, i, i) ~= '"' then
					err("expected a key")
				end
				local k = str()
				ws()
				if string.sub(s, i, i) ~= ":" then
					err("expected :")
				end
				i += 1
				t[k] = value()
				ws()
				local d = string.sub(s, i, i)
				i += 1
				if d == "}" then
					return t
				elseif d ~= "," then
					err("expected , or }")
				end
			end
		elseif c == "[" then
			i += 1
			local t = {}
			ws()
			if string.sub(s, i, i) == "]" then
				i += 1
				return t
			end
			local k = 0
			while true do
				k += 1
				t[k] = value()
				ws()
				local d = string.sub(s, i, i)
				i += 1
				if d == "]" then
					return t
				elseif d ~= "," then
					err("expected , or ]")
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
				err("unexpected " .. c)
			end
			i += #num
			return tonumber(num)
		end
	end
	local v = value()
	ws()
	if i <= n then
		err("trailing data")
	end
	return v
end

local function esc(s: string): string
	return '"' .. string.gsub(s, '[%c"\\]', function(c)
		if c == '"' then
			return '\\"'
		elseif c == "\\" then
			return "\\\\"
		elseif c == "\n" then
			return "\\n"
		end
		return string.format("\\u%04x", string.byte(c))
	end) .. '"'
end

function M.encode(v: any): string
	local t = type(v)
	if t == "string" then
		return esc(v)
	elseif t == "number" then
		if v == math.floor(v) and math.abs(v) < 1e15 then
			return string.format("%d", v)
		end
		return string.format("%.17g", v)
	elseif t == "boolean" then
		return tostring(v)
	elseif t == "table" then
		if v[1] ~= nil then
			local parts = {}
			for _, x in v do
				table.insert(parts, M.encode(x))
			end
			return "[" .. table.concat(parts, ",") .. "]"
		end
		local ks = {}
		for k in v do
			table.insert(ks, tostring(k))
		end
		table.sort(ks)
		local parts = {}
		for _, k in ks do
			table.insert(parts, esc(k) .. ":" .. M.encode(v[k]))
		end
		return "{" .. table.concat(parts, ",") .. "}"
	end
	return "null"
end

return M
