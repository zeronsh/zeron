--!nonstrict
-- Lane 08: a fake host for p08_canvas_harness.luau, on top of pan_ui.luau.
-- p08_combo_test.py puts both at the plugin root of a scratch copy and makes
-- every module that reads the globals `ui` or `zeron` require them from here
-- (required modules see no globals under the luau CLI).
--
--   clip      what the system clipboard holds: text, html, types[mime],
--             image (a bitmap or nil), files (a list or nil)
--   calls     service calls made: { name, args }
--   results   [name] = the reply (a table, or a function of args)
--   handlers  [name] = a real service handler (args) -> reply, errors fail
--
-- The window has no global `zeron` (p08_combo_test.py injects this one into
-- engine and service modules only) and its plugin library has no json:
-- only the service side encodes (json_encode, for fake service replies).

local Pan = require("./pan_ui")
local M = { Pan = Pan, ui = Pan.ui, clip = {}, calls = {}, results = {}, handlers = {}, timers = {} }

local function promise(value: any, fail: any?)
	return {
		after = function(self, ok, err)
			if fail ~= nil then
				if err then
					err(fail)
				end
			elseif ok then
				ok(value)
			end
			return self
		end,
		await = function()
			return value
		end,
	}
end
M.promise = promise

rawset(M.ui, "clipboard", {
	read = function()
		return M.clip.text or ""
	end,
	read_html = function()
		return M.clip.html or ""
	end,
	read_type = function(mime)
		return (M.clip.types or {})[mime]
	end,
	read_image = function()
		return promise(M.clip.image)
	end,
	read_files = function()
		return M.clip.files
	end,
	-- (one system clipboard for every window)
	write = function(v)
		if type(v) == "table" then
			M.clip = { text = v.text, html = v.html, types = v.types }
		else
			M.clip = { text = v }
		end
		return true
	end,
	write_image = function(_b)
		return promise(true)
	end,
})
rawset(M.ui, "after", function(_ms, f)
	table.insert(M.timers, f)
end)
-- (the plugin's zeron library: its store keeps a shared state; writes go
-- nowhere, as if Zeron had not answered yet)
rawset(M.ui, "shared", function(_key, v)
	return Pan.state(v)
end)

local service = {
	call = function(_self, name, args, _opts)
		table.insert(M.calls, { name = name, args = args })
		local h = M.handlers[name]
		if h then
			local ok, out = pcall(h, args)
			return if ok then promise(out) else promise(nil, out)
		end
		local r = M.results[name]
		if type(r) == "function" then
			r = r(args)
		end
		if r == nil then
			return promise(nil, "no fake reply for " .. tostring(name))
		end
		return promise(r)
	end,
}
rawset(M.ui, "invoke", function(_name, _args) end)
-- (the library's service calls come here; nothing else answers)
rawset(M.ui, "call", function(name, args)
	if type(name) == "string" and string.sub(name, -13) == ".service_call" and type(args) == "table" then
		return service:call(args.method, args.args)
	end
	return promise(nil, "no host")
end)
M.zeron = {
	service = function()
		return service
	end,
	context = function(_k)
		return nil
	end,
	toast = function(_t) end,
	compose = function(_t) end,
}

-- JSON as the service's zeron.json.encode writes it (keys sorted).
local function json_encode(v: any): string
	local t = type(v)
	if v == nil then
		return "null"
	elseif t == "boolean" then
		return tostring(v)
	elseif t == "number" then
		if v ~= v or v == math.huge or v == -math.huge then
			return "null"
		end
		return if v == math.floor(v) and math.abs(v) < 1e15 then string.format("%d", v) else string.format("%.17g", v)
	elseif t == "string" then
		local esc = string.gsub(v, '[%c"\\]', function(c)
			local named = { ['"'] = '\\"', ["\\"] = "\\\\", ["\n"] = "\\n", ["\r"] = "\\r", ["\t"] = "\\t" }
			return named[c] or string.format("\\u%04x", string.byte(c))
		end)
		return '"' .. esc .. '"'
	elseif t == "table" then
		local n = #v
		if n > 0 or next(v) == nil then
			local parts = {}
			for i = 1, n do
				parts[i] = json_encode(v[i])
			end
			return "[" .. table.concat(parts, ",") .. "]"
		end
		local keys = {}
		for k in v do
			table.insert(keys, tostring(k))
		end
		table.sort(keys)
		local parts = {}
		for _, k in keys do
			table.insert(parts, json_encode(k) .. ":" .. json_encode(v[k]))
		end
		return "{" .. table.concat(parts, ",") .. "}"
	end
	return "null"
end
M.json_encode = json_encode

-- And reads it (strict: one value, nothing after it; errors on bad input).
local function json_decode(text: string): any
	assert(type(text) == "string", "not text")
	local i = 1
	local function ws()
		i = string.find(text, "[^ \t\r\n]", i) or (#text + 1)
	end
	local value
	local function str(): string
		local out = {}
		i += 1
		while true do
			local c = string.sub(text, i, i)
			if c == "" then
				error("unterminated string")
			elseif c == '"' then
				i += 1
				return table.concat(out)
			elseif c == "\\" then
				local e = string.sub(text, i + 1, i + 1)
				local map = { ['"'] = '"', ["\\"] = "\\", ["/"] = "/", b = "\b", f = "\f", n = "\n", r = "\r", t = "\t" }
				if map[e] then
					table.insert(out, map[e])
					i += 2
				elseif e == "u" then
					local hex = string.sub(text, i + 2, i + 5)
					assert(string.match(hex, "^%x%x%x%x$"), "bad escape")
					table.insert(out, utf8.char(tonumber(hex, 16) :: number))
					i += 6
				else
					error("bad escape")
				end
			elseif string.byte(c) < 32 then
				error("control character in string")
			else
				table.insert(out, c)
				i += 1
			end
		end
	end
	function value(): any
		ws()
		local c = string.sub(text, i, i)
		if c == "{" then
			local t = {}
			i += 1
			ws()
			if string.sub(text, i, i) == "}" then
				i += 1
				return t
			end
			while true do
				ws()
				assert(string.sub(text, i, i) == '"', "expected a key")
				local k = str()
				ws()
				assert(string.sub(text, i, i) == ":", "expected :")
				i += 1
				t[k] = value()
				ws()
				local d = string.sub(text, i, i)
				i += 1
				if d == "}" then
					return t
				end
				assert(d == ",", "expected , or }")
			end
		elseif c == "[" then
			local t = {}
			i += 1
			ws()
			if string.sub(text, i, i) == "]" then
				i += 1
				return t
			end
			while true do
				table.insert(t, value())
				ws()
				local d = string.sub(text, i, i)
				i += 1
				if d == "]" then
					return t
				end
				assert(d == ",", "expected , or ]")
			end
		elseif c == '"' then
			return str()
		elseif string.sub(text, i, i + 3) == "true" then
			i += 4
			return true
		elseif string.sub(text, i, i + 4) == "false" then
			i += 5
			return false
		elseif string.sub(text, i, i + 3) == "null" then
			i += 4
			return nil
		end
		local num = string.match(text, "^-?%d+%.?%d*[eE]?[-+]?%d*", i)
		assert(num and num ~= "" and num ~= "-", "unexpected " .. (if c == "" then "end" else c))
		i += #num
		return tonumber(num)
	end
	local v = value()
	ws()
	assert(i > #text, "text after the value")
	return v
end
M.json_decode = json_decode
M.zeron.json = { encode = json_encode, decode = json_decode }

function M.tick()
	local due = M.timers
	M.timers = {}
	for _, f in due do
		f()
	end
end

return M
