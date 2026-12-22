--!nonstrict
-- JavaScript source to a syntax tree for script nodes (code_js.luau runs it).
-- The language is the part of ES2020 a drawing script uses: functions and
-- arrows, let/const/var, destructuring, spread, template strings, loops with
-- labels, switch, try/catch/finally, throw, new, ?. and ??, classes (fields,
-- #private, get/set, static, extends/super), object getters/setters and
-- regular expression literals (code_js_regex.luau). Generators, async and
-- modules are reported as errors.
local M = {}

local function fail(line, msg)
	error({ js_syntax = true, line = line, message = msg }, 0)
end
M.fail = fail

-- ── lexer ───────────────────────────────────────────────────────────────

local PUNCT = {
	">>>=", "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=",
	"=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=", "/=", "%=",
	"&=", "|=", "^=", "**", "<<", ">>",
}
local SINGLE = "{}()[];,<>+-*/%&|^!~?:=.@#"
local BY_LEN = { {}, {}, {}, {} }
for _, p in PUNCT do
	BY_LEN[#p][p] = true
end

local function is_id_start(b)
	return b and ((b >= 97 and b <= 122) or (b >= 65 and b <= 90) or b == 95 or b == 36 or b >= 128)
end
local function is_id(b)
	return b and (is_id_start(b) or (b >= 48 and b <= 57))
end
local function is_digit(b)
	return b and b >= 48 and b <= 57
end

local lex

-- After these a "/" starts a regular expression, not a division.
local RE_AFTER_WORD = {
	["return"] = true, typeof = true, case = true, ["do"] = true, ["else"] = true, ["in"] = true, of = true,
	new = true, delete = true, void = true, throw = true, instanceof = true, yield = true, await = true,
}
local function regex_allowed(prev)
	if prev == nil then return true end
	if prev.k == "p" then return prev.v ~= ")" and prev.v ~= "]" and prev.v ~= "}" end
	if prev.k == "id" then return RE_AFTER_WORD[prev.v] == true end
	return false
end

local function read_regex(src, i, line)
	-- src[i] is the opening "/"
	local j = i + 1
	local in_class = false
	while true do
		local c = string.byte(src, j)
		if c == nil or c == 10 or c == 13 then fail(line, "Unterminated regular expression") end
		if c == 92 then
			j += 2
		else
			if c == 91 then in_class = true
			elseif c == 93 then in_class = false
			elseif c == 47 and not in_class then break end
			j += 1
		end
	end
	local body = string.sub(src, i + 1, j - 1)
	local k = j + 1
	while is_id(string.byte(src, k)) do k += 1 end
	return body, string.sub(src, j + 1, k - 1), k
end

local function read_escape(src, i, line)
	-- src[i] is the char after the backslash; returns text, next index, line
	local c = string.sub(src, i, i)
	if c == "n" then return "\n", i + 1, line end
	if c == "t" then return "\t", i + 1, line end
	if c == "r" then return "\r", i + 1, line end
	if c == "b" then return "\b", i + 1, line end
	if c == "f" then return "\f", i + 1, line end
	if c == "v" then return "\v", i + 1, line end
	if c == "0" and not is_digit(string.byte(src, i + 1)) then return "\0", i + 1, line end
	if c == "x" then
		local h = string.match(src, "^%x%x", i + 1)
		if not h then fail(line, "Invalid hexadecimal escape sequence") end
		return utf8.char(tonumber(h, 16)), i + 3, line
	end
	if c == "u" then
		local h, j
		if string.sub(src, i + 1, i + 1) == "{" then
			h = string.match(src, "^(%x+)}", i + 2)
			j = if h then i + 3 + #h else nil
		else
			h = string.match(src, "^%x%x%x%x", i + 1)
			j = if h then i + 5 else nil
		end
		if not h then fail(line, "Invalid Unicode escape sequence") end
		local cp = tonumber(h, 16)
		-- a surrogate pair written as two escapes
		if cp >= 0xD800 and cp <= 0xDBFF then
			local lo = string.match(src, "^\\u(%x%x%x%x)", j)
			local lv = lo and tonumber(lo, 16)
			if lv and lv >= 0xDC00 and lv <= 0xDFFF then
				cp = 0x10000 + (cp - 0xD800) * 1024 + (lv - 0xDC00)
				j += 6
			else
				cp = 0xFFFD
			end
		elseif cp > 0x10FFFF or (cp >= 0xDC00 and cp <= 0xDFFF) then
			cp = 0xFFFD
		end
		return utf8.char(cp), j, line
	end
	if c == "\r" then
		if string.sub(src, i + 1, i + 1) == "\n" then return "", i + 2, line + 1 end
		return "", i + 1, line + 1
	end
	if c == "\n" then return "", i + 1, line + 1 end
	if c == "" then fail(line, "Unterminated string") end
	-- any other character stands for itself (\' \" \\ \` \$)
	local n = utf8.offset(src, 2, i) or (i + 1)
	return string.sub(src, i, n - 1), n, line
end

local function read_number(src, i, line)
	local s = string.match(src, "^0[xX][%x_]+", i)
	local v
	if s then
		v = tonumber((string.gsub(string.sub(s, 3), "_", "")), 16)
	else
		s = string.match(src, "^0[oO][0-7_]+", i)
		if s then
			v = tonumber((string.gsub(string.sub(s, 3), "_", "")), 8)
		else
			s = string.match(src, "^0[bB][01_]+", i)
			if s then
				v = tonumber((string.gsub(string.sub(s, 3), "_", "")), 2)
			else
				s = string.match(src, "^[%d_]*%.?[%d_]*", i)
				local e = string.match(src, "^[eE][+-]?%d+", i + #s)
				if e then s ..= e end
				if s == "." or s == "" then fail(line, "Invalid number") end
				v = tonumber((string.gsub(s, "_", "")))
			end
		end
	end
	if not v then fail(line, "Invalid number " .. s) end
	local after = string.byte(src, i + #s)
	if after == 110 then fail(line, "BigInt literals are not supported") end
	if is_id_start(after) then fail(line, "Identifier directly after number") end
	return v, i + #s
end

-- The tokens of `src` from byte `i` until `stop` (a "}" closing a template
-- expression) or the end. Each token: { k, v, line, nl }.
lex = function(src, i, line, stop)
	local out = {}
	local nl = true
	local n = #src
	local depth = 0
	while true do
		-- whitespace and comments
		while i <= n do
			local b = string.byte(src, i)
			if b == 10 then
				line += 1
				nl = true
				i += 1
			elseif b == 32 or b == 9 or b == 13 or b == 11 or b == 12 then
				i += 1
			elseif b == 0xC2 and string.byte(src, i + 1) == 0xA0 then
				i += 2
			elseif b == 0xEF and string.byte(src, i + 1) == 0xBB and string.byte(src, i + 2) == 0xBF then
				i += 3
			elseif b == 0xE2 and string.byte(src, i + 1) == 0x80 and (string.byte(src, i + 2) == 0xA8 or string.byte(src, i + 2) == 0xA9) then
				line += 1
				nl = true
				i += 3
			elseif b == 47 and string.byte(src, i + 1) == 47 then
				local e = string.find(src, "\n", i, true)
				i = if e then e else n + 1
			elseif b == 47 and string.byte(src, i + 1) == 42 then
				local e = string.find(src, "*/", i + 2, true)
				if not e then fail(line, "Unterminated comment") end
				local _, lines = string.gsub(string.sub(src, i, e), "\n", "")
				if lines > 0 then
					line += lines
					nl = true
				end
				i = e + 2
			else
				break
			end
		end
		if i > n then
			if stop then fail(line, "Unterminated template literal") end
			table.insert(out, { k = "eof", line = line, nl = true })
			return out, i, line
		end
		local b = string.byte(src, i)
		local tok
		if is_id_start(b) then
			local j = i
			while j <= n and is_id(string.byte(src, j)) do
				j += 1
			end
			tok = { k = "id", v = string.sub(src, i, j - 1) }
			i = j
		elseif is_digit(b) or (b == 46 and is_digit(string.byte(src, i + 1))) then
			local v
			v, i = read_number(src, i, line)
			tok = { k = "num", v = v }
		elseif b == 47 and regex_allowed(out[#out]) then
			local body, flags, j = read_regex(src, i, line)
			tok = { k = "re", v = body, flags = flags }
			i = j
		elseif b == 34 or b == 39 then
			local q = b
			local parts = {}
			local j = i + 1
			local start_line = line
			while true do
				local c = string.byte(src, j)
				if c == nil or c == 10 then fail(start_line, "Unterminated string") end
				if c == q then break end
				if c == 92 then
					local t
					t, j, line = read_escape(src, j + 1, line)
					table.insert(parts, t)
				else
					local k = j
					while true do
						local d = string.byte(src, k)
						if d == nil or d == q or d == 92 or d == 10 then break end
						k += 1
					end
					table.insert(parts, string.sub(src, j, k - 1))
					j = k
				end
			end
			tok = { k = "str", v = table.concat(parts) }
			i = j + 1
		elseif b == 96 then
			-- template: strings and expressions, each expression its own token list
			local strs, exprs = {}, {}
			local cur = {}
			local j = i + 1
			local tline = line
			while true do
				local c = string.byte(src, j)
				if c == nil then fail(tline, "Unterminated template literal") end
				if c == 96 then
					j += 1
					break
				elseif c == 92 then
					local t
					t, j, line = read_escape(src, j + 1, line)
					table.insert(cur, t)
				elseif c == 36 and string.byte(src, j + 1) == 123 then
					table.insert(strs, table.concat(cur))
					cur = {}
					local toks
					toks, j, line = lex(src, j + 2, line, true)
					table.insert(exprs, toks)
				else
					if c == 10 then line += 1 end
					if c == 13 then
						-- CRLF and CR read as LF in a template
						table.insert(cur, "\n")
						if string.byte(src, j + 1) == 10 then j += 1 end
						line += 1
						j += 1
					else
						table.insert(cur, string.char(c))
						j += 1
					end
				end
			end
			table.insert(strs, table.concat(cur))
			tok = { k = "tpl", strs = strs, exprs = exprs }
			i = j
		else
			local p
			for len = 4, 2, -1 do
				local s = string.sub(src, i, i + len - 1)
				if BY_LEN[len][s] then
					p = s
					break
				end
			end
			if p == "?." and is_digit(string.byte(src, i + 2)) then
				p = nil
			end
			if not p then
				local c = string.sub(src, i, i)
				if string.find(SINGLE, c, 1, true) then
					p = c
				else
					fail(line, "Unexpected character " .. c)
				end
			end
			if stop then
				if p == "{" then
					depth += 1
				elseif p == "}" then
					if depth == 0 then
						table.insert(out, { k = "eof", line = line, nl = true })
						return out, i + 1, line
					end
					depth -= 1
				end
			end
			tok = { k = "p", v = p }
			i += #p
		end
		tok.line = line
		tok.nl = nl
		nl = false
		table.insert(out, tok)
	end
end

function M.tokens(src)
	return (lex(src, 1, 1, nil))
end

-- ── parser ──────────────────────────────────────────────────────────────

local RESERVED = {
	["break"] = true, case = true, catch = true, class = true, const = true, continue = true, debugger = true,
	default = true, delete = true, ["do"] = true, ["else"] = true, export = true, extends = true, finally = true,
	["for"] = true, ["function"] = true, ["if"] = true, import = true, ["in"] = true, instanceof = true, new = true,
	["return"] = true, super = true, switch = true, this = true, throw = true, try = true, typeof = true, var = true,
	void = true, ["while"] = true, with = true, yield = true, let = false, static = false,
	["null"] = true, ["true"] = true, ["false"] = true,
}

local BIN = {
	["??"] = 1, ["||"] = 2, ["&&"] = 3, ["|"] = 4, ["^"] = 5, ["&"] = 6,
	["=="] = 7, ["!="] = 7, ["==="] = 7, ["!=="] = 7,
	["<"] = 8, [">"] = 8, ["<="] = 8, [">="] = 8, instanceof = 8, ["in"] = 8,
	["<<"] = 9, [">>"] = 9, [">>>"] = 9, ["+"] = 10, ["-"] = 10, ["*"] = 11, ["/"] = 11, ["%"] = 11, ["**"] = 12,
}
local ASSIGN = {
	["="] = true, ["+="] = "+", ["-="] = "-", ["*="] = "*", ["/="] = "/", ["%="] = "%", ["**="] = "**",
	["<<="] = "<<", [">>="] = ">>", [">>>="] = ">>>", ["&="] = "&", ["|="] = "|", ["^="] = "^",
	["&&="] = "&&", ["||="] = "||", ["??="] = "??",
}

local P = {}
P.__index = P

local function parser(toks)
	return setmetatable({ t = toks, i = 1, fns = 0, no_in = false }, P)
end

function P:peek(o)
	return self.t[self.i + (o or 0)] or self.t[#self.t]
end
function P:next()
	local t = self.t[self.i]
	if t.k ~= "eof" then
		self.i += 1
	end
	return t
end
function P:is(v, o)
	local t = self:peek(o)
	return (t.k == "p" or t.k == "id") and t.v == v
end
function P:isp(v, o)
	local t = self:peek(o)
	return t.k == "p" and t.v == v
end
function P:eat(v)
	if self:is(v) then
		return self:next()
	end
	return nil
end
local function describe(t)
	if t.k == "eof" then return "end of input" end
	if t.k == "str" then return "string" end
	if t.k == "num" then return "number" end
	if t.k == "tpl" then return "template" end
	return "'" .. tostring(t.v) .. "'"
end
function P:expect(v)
	local t = self:peek()
	if (t.k == "p" or t.k == "id") and t.v == v then
		return self:next()
	end
	fail(t.line, "Expected '" .. v .. "' but found " .. describe(t))
end
function P:semi()
	if self:eat(";") then return end
	local t = self:peek()
	if t.k == "eof" or t.nl or (t.k == "p" and t.v == "}") then return end
	fail(t.line, "Unexpected " .. describe(t) .. " (missing ';'?)")
end
function P:ident()
	local t = self:peek()
	if t.k ~= "id" or RESERVED[t.v] then
		fail(t.line, "Expected a name but found " .. describe(t))
	end
	self:next()
	return t.v
end

-- Statements ----------------------------------------------------------------

function P:program()
	local body = {}
	local start = self.fns
	while self:peek().k ~= "eof" do
		table.insert(body, self:statement())
	end
	return { type = "Program", body = body, line = 1, hasFn = self.fns > start }
end

function P:block()
	local line = self:expect("{").line
	local start = self.fns
	local body = {}
	while not self:isp("}") do
		if self:peek().k == "eof" then fail(line, "Unclosed '{'") end
		table.insert(body, self:statement())
	end
	self:next()
	return { type = "Block", body = body, line = line, hasFn = self.fns > start }
end

local UNSUPPORTED = {
	import = "Script nodes cannot import modules",
	export = "Script nodes cannot export",
	with = "'with' is not supported",
	yield = "Generators are not supported",
	async = nil,
}

function P:statement()
	local t = self:peek()
	local line = t.line
	if t.k == "p" then
		if t.v == "{" then return self:block() end
		if t.v == ";" then
			self:next()
			return { type = "Empty", line = line }
		end
	elseif t.k == "id" then
		local v = t.v
		if UNSUPPORTED[v] then fail(line, UNSUPPORTED[v]) end
		if v == "var" or v == "const" or (v == "let" and (self:peek(1).k == "id" or self:isp("[", 1) or self:isp("{", 1))) then
			local d = self:declaration()
			self:semi()
			return d
		elseif v == "class" then
			local c = self:class_expr(true)
			return { type = "Var", kind = "let", decls = { { target = { type = "Id", name = c.name, line = line }, init = c } }, line = line }
		elseif v == "function" then
			return self:func_decl()
		elseif v == "async" and self:is("function", 1) then
			fail(line, "Async functions are not supported")
		elseif v == "if" then
			self:next()
			self:expect("(")
			local test = self:expression()
			self:expect(")")
			local cons = self:statement()
			local alt = nil
			if self:eat("else") then alt = self:statement() end
			return { type = "If", test = test, cons = cons, alt = alt, line = line }
		elseif v == "for" then
			return self:for_statement()
		elseif v == "while" then
			self:next()
			self:expect("(")
			local test = self:expression()
			self:expect(")")
			local start = self.fns
			local body = self:statement()
			return { type = "While", test = test, body = body, line = line, hasFn = self.fns > start }
		elseif v == "do" then
			self:next()
			local start = self.fns
			local body = self:statement()
			self:expect("while")
			self:expect("(")
			local test = self:expression()
			self:expect(")")
			self:eat(";")
			return { type = "DoWhile", test = test, body = body, line = line, hasFn = self.fns > start }
		elseif v == "return" then
			self:next()
			local arg = nil
			local n = self:peek()
			if not (n.nl or n.k == "eof" or (n.k == "p" and (n.v == ";" or n.v == "}"))) then
				arg = self:expression()
			end
			self:semi()
			return { type = "Return", arg = arg, line = line }
		elseif v == "break" or v == "continue" then
			self:next()
			local label = nil
			local n = self:peek()
			if n.k == "id" and not n.nl and not RESERVED[n.v] then
				label = n.v
				self:next()
			end
			self:semi()
			return { type = if v == "break" then "Break" else "Continue", label = label, line = line }
		elseif v == "throw" then
			self:next()
			if self:peek().nl then fail(line, "Illegal newline after throw") end
			local arg = self:expression()
			self:semi()
			return { type = "Throw", arg = arg, line = line }
		elseif v == "try" then
			self:next()
			local block = self:block()
			local param, handler, finalizer = nil, nil, nil
			if self:eat("catch") then
				if self:eat("(") then
					param = self:binding_target()
					self:expect(")")
				end
				handler = self:block()
			end
			if self:eat("finally") then finalizer = self:block() end
			if not handler and not finalizer then fail(line, "Missing catch or finally after try") end
			return { type = "Try", block = block, param = param, handler = handler, finalizer = finalizer, line = line }
		elseif v == "switch" then
			self:next()
			self:expect("(")
			local disc = self:expression()
			self:expect(")")
			self:expect("{")
			local start = self.fns
			local cases = {}
			while not self:eat("}") do
				local test = nil
				local cl = self:peek().line
				if self:eat("case") then
					test = self:expression()
				elseif self:eat("default") then
					test = false
				else
					fail(self:peek().line, "Expected case or default in switch")
				end
				self:expect(":")
				local body = {}
				while not (self:is("case") or self:is("default") or self:isp("}")) do
					if self:peek().k == "eof" then fail(cl, "Unclosed switch") end
					table.insert(body, self:statement())
				end
				table.insert(cases, { test = test, body = body })
			end
			return { type = "Switch", disc = disc, cases = cases, line = line, hasFn = self.fns > start }
		elseif v == "debugger" then
			self:next()
			self:semi()
			return { type = "Empty", line = line }
		elseif not RESERVED[v] and self:isp(":", 1) then
			self:next()
			self:next()
			local body = self:statement()
			return { type = "Labeled", label = v, body = body, line = line }
		end
	end
	local e = self:expression()
	self:semi()
	return { type = "Expr", expr = e, line = line }
end

function P:declaration()
	local t = self:next()
	local kind = t.v
	local decls = {}
	repeat
		local target = self:binding_target()
		local init = nil
		if self:eat("=") then
			init = self:assign()
		elseif kind == "const" and not (self:is("of") or self:is("in")) then
			fail(t.line, "Missing initializer in const declaration")
		end
		table.insert(decls, { target = target, init = init })
	until not self:eat(",")
	return { type = "Var", kind = kind, decls = decls, line = t.line }
end

-- A name or a destructuring pattern.
function P:binding_target()
	local t = self:peek()
	if t.k == "p" and t.v == "[" then
		self:next()
		local elems = {}
		while not self:eat("]") do
			if self:isp(",") then
				self:next()
				table.insert(elems, false)
				continue
			end
			if self:eat("...") then
				table.insert(elems, { type = "Rest", arg = self:binding_target() })
			else
				local target = self:binding_target()
				if self:eat("=") then
					target = { type = "Default", target = target, value = self:assign() }
				end
				table.insert(elems, target)
			end
			if not self:isp("]") then self:expect(",") end
		end
		return { type = "ArrayPattern", elems = elems, line = t.line }
	elseif t.k == "p" and t.v == "{" then
		self:next()
		local props = {}
		local rest = nil
		while not self:eat("}") do
			if self:eat("...") then
				rest = self:binding_target()
			else
				local key, computed
				local kt = self:peek()
				if kt.k == "p" and kt.v == "[" then
					self:next()
					key = self:assign()
					computed = true
					self:expect("]")
				elseif kt.k == "id" or kt.k == "str" then
					self:next()
					key = kt.v
				elseif kt.k == "num" then
					self:next()
					key = kt.v
				else
					fail(kt.line, "Unexpected " .. describe(kt) .. " in pattern")
				end
				local target
				if self:eat(":") then
					target = self:binding_target()
				else
					if computed or kt.k ~= "id" or RESERVED[key] then fail(kt.line, "Expected ':' in pattern") end
					target = { type = "Id", name = key, line = kt.line }
				end
				if self:eat("=") then
					target = { type = "Default", target = target, value = self:assign() }
				end
				table.insert(props, { key = key, computed = computed, target = target })
			end
			if not self:isp("}") then self:expect(",") end
		end
		return { type = "ObjectPattern", props = props, rest = rest, line = t.line }
	end
	return { type = "Id", name = self:ident(), line = t.line }
end

function P:for_statement()
	local line = self:next().line
	if self:is("await") then fail(line, "for await is not supported") end
	self:expect("(")
	local start = self.fns
	local init = nil
	if self:isp(";") then
		-- no init
	elseif self:is("var") or self:is("const") or (self:is("let") and (self:peek(1).k == "id" or self:isp("[", 1) or self:isp("{", 1))) then
		local saved = self.no_in
		self.no_in = true
		init = self:declaration()
		self.no_in = saved
	else
		local saved = self.no_in
		self.no_in = true
		init = { type = "Expr", expr = self:expression(), line = line }
		self.no_in = saved
	end
	if init and (self:is("of") or self:is("in")) then
		local kind = self:next().v
		local left
		if init.type == "Var" then
			if #init.decls ~= 1 or init.decls[1].init then fail(line, "Invalid left side in for-" .. kind) end
			left = init
		else
			left = { type = "Assign", target = self:to_pattern(init.expr) }
		end
		local right = if kind == "of" then self:assign() else self:expression()
		self:expect(")")
		local body = self:statement()
		return { type = if kind == "of" then "ForOf" else "ForIn", left = left, right = right, body = body, line = line, hasFn = self.fns > start }
	end
	self:expect(";")
	local test = if self:isp(";") then nil else self:expression()
	self:expect(";")
	local update = if self:isp(")") then nil else self:expression()
	self:expect(")")
	local body = self:statement()
	return { type = "For", init = init, test = test, update = update, body = body, line = line, hasFn = self.fns > start }
end

function P:func_decl()
	local line = self:next().line
	if self:isp("*") then fail(line, "Generators are not supported") end
	local name = self:ident()
	local f = self:func_rest(name, false, line)
	return { type = "FuncDecl", name = name, fn = f, line = line }
end

function P:params()
	self:expect("(")
	local params = {}
	while not self:eat(")") do
		if self:eat("...") then
			table.insert(params, { type = "Rest", arg = self:binding_target() })
			self:eat(",")
			self:expect(")")
			break
		end
		local target = self:binding_target()
		if self:eat("=") then
			target = { type = "Default", target = target, value = self:assign() }
		end
		table.insert(params, target)
		if not self:isp(")") then self:expect(",") end
	end
	return params
end

function P:func_rest(name, arrow, line)
	self.fns += 1
	local params = self:params()
	local saved = self.no_in
	self.no_in = false
	local body = self:block()
	self.no_in = saved
	return { type = "Function", name = name, params = params, body = body, arrow = arrow, line = line }
end

-- Expressions ------------------------------------------------------------------

function P:expression()
	local e = self:assign()
	if self:isp(",") then
		local list = { e }
		while self:eat(",") do
			table.insert(list, self:assign())
		end
		return { type = "Seq", list = list, line = e.line }
	end
	return e
end

-- An expression written where a pattern goes ([a, b] = …, for (x of …)).
function P:to_pattern(e)
	local t = e.type
	if t == "Id" or t == "Member" then
		return e
	elseif t == "Array" then
		local elems = {}
		for _, x in e.elems do
			if x == false then
				table.insert(elems, false)
			elseif x.type == "Spread" then
				table.insert(elems, { type = "Rest", arg = self:to_pattern(x.arg) })
			else
				table.insert(elems, self:to_pattern(x))
			end
		end
		return { type = "ArrayPattern", elems = elems, line = e.line }
	elseif t == "Object" then
		local props, rest = {}, nil
		for _, p in e.props do
			if p.kind == "spread" then
				rest = self:to_pattern(p.value)
			else
				table.insert(props, { key = p.key, computed = p.computed, target = self:to_pattern(p.value) })
			end
		end
		return { type = "ObjectPattern", props = props, rest = rest, line = e.line }
	elseif t == "Assign" and e.op == "=" then
		return { type = "Default", target = self:to_pattern(e.target), value = e.value }
	end
	fail(e.line, "Invalid assignment target")
end

-- `(` … `)` followed by `=>`?
function P:arrow_ahead()
	local depth = 0
	local j = self.i
	while true do
		local t = self.t[j]
		if not t or t.k == "eof" then return false end
		if t.k == "p" then
			if t.v == "(" or t.v == "[" or t.v == "{" then
				depth += 1
			elseif t.v == ")" or t.v == "]" or t.v == "}" then
				depth -= 1
				if depth == 0 then
					local n = self.t[j + 1]
					return n and n.k == "p" and n.v == "=>" and not n.nl
				end
			end
		end
		j += 1
	end
end

function P:arrow(params, line)
	self.fns += 1
	self:expect("=>")
	local saved = self.no_in
	self.no_in = false
	local body
	if self:isp("{") then
		body = self:block()
	else
		local e = self:assign()
		body = { type = "Block", body = { { type = "Return", arg = e, line = e.line } }, line = e.line, hasFn = true }
	end
	self.no_in = saved
	return { type = "Function", params = params, body = body, arrow = true, line = line }
end

function P:assign()
	local t = self:peek()
	if t.k == "id" and t.v == "async" and (self:isp("(", 1) or self:peek(1).k == "id") and not self:peek(1).nl then
		fail(t.line, "Async functions are not supported")
	end
	if t.k == "id" and not RESERVED[t.v] and self:isp("=>", 1) then
		self:next()
		return self:arrow({ { type = "Id", name = t.v, line = t.line } }, t.line)
	end
	if t.k == "p" and t.v == "(" and self:arrow_ahead() then
		local params = self:params()
		return self:arrow(params, t.line)
	end
	if t.k == "id" and t.v == "yield" then fail(t.line, "Generators are not supported") end
	local left = self:conditional()
	local op = self:peek()
	if op.k == "p" and ASSIGN[op.v] then
		self:next()
		local target
		if op.v == "=" then
			target = self:to_pattern(left)
		else
			if left.type ~= "Id" and left.type ~= "Member" then fail(op.line, "Invalid assignment target") end
			target = left
		end
		local value = self:assign()
		return { type = "Assign", op = op.v, target = target, value = value, line = op.line }
	end
	return left
end

function P:conditional()
	local test = self:binary(1)
	if self:isp("?") then
		local line = self:next().line
		local saved = self.no_in
		self.no_in = false
		local cons = self:assign()
		self.no_in = saved
		self:expect(":")
		local alt = self:assign()
		return { type = "Cond", test = test, cons = cons, alt = alt, line = line }
	end
	return test
end

function P:binary(min)
	local left = self:unary()
	while true do
		local t = self:peek()
		local op = (t.k == "p" or t.k == "id") and t.v
		local prec = op and BIN[op]
		if not prec or prec < min or (op == "in" and self.no_in) then
			break
		end
		if t.k == "id" and op ~= "in" and op ~= "instanceof" then
			break
		end
		self:next()
		-- ** is right associative
		local right = if op == "**" then self:binary(prec) else self:binary(prec + 1)
		local kind = if op == "&&" or op == "||" or op == "??" then "Logical" else "Binary"
		left = { type = kind, op = op, left = left, right = right, line = t.line }
	end
	return left
end

local UNARY = { ["!"] = true, ["-"] = true, ["+"] = true, ["~"] = true, typeof = true, void = true, delete = true }

function P:unary()
	local t = self:peek()
	if (t.k == "p" or t.k == "id") and UNARY[t.v] and (t.k == "p" or t.v == "typeof" or t.v == "void" or t.v == "delete") then
		self:next()
		local arg = self:unary()
		if self:isp("**") then fail(t.line, "Use parentheses around a unary expression before **") end
		return { type = "Unary", op = t.v, arg = arg, line = t.line }
	end
	if t.k == "p" and (t.v == "++" or t.v == "--") then
		self:next()
		local arg = self:unary()
		if arg.type ~= "Id" and arg.type ~= "Member" then fail(t.line, "Invalid target for " .. t.v) end
		return { type = "Update", op = t.v, prefix = true, arg = arg, line = t.line }
	end
	if t.k == "id" and t.v == "await" then fail(t.line, "await is not supported") end
	local e = self:postfix()
	return e
end

function P:postfix()
	local e = self:call_member()
	local t = self:peek()
	if t.k == "p" and (t.v == "++" or t.v == "--") and not t.nl then
		if e.type ~= "Id" and e.type ~= "Member" then fail(t.line, "Invalid target for " .. t.v) end
		self:next()
		return { type = "Update", op = t.v, prefix = false, arg = e, line = t.line }
	end
	return e
end

function P:args()
	self:expect("(")
	local list = {}
	while not self:eat(")") do
		if self:eat("...") then
			table.insert(list, { type = "Spread", arg = self:assign() })
		else
			table.insert(list, self:assign())
		end
		if not self:isp(")") then self:expect(",") end
	end
	return list
end

function P:prop_name()
	local t = self:next()
	if t.k == "id" or t.k == "str" then
		return t.v
	elseif t.k == "num" then
		return t.v
	elseif t.k == "p" and t.v == "#" then
		fail(t.line, "Private names are not supported")
	end
	fail(t.line, "Expected a property name but found " .. describe(t))
end

function P:call_member()
	local e
	local t = self:peek()
	if t.k == "id" and t.v == "new" then
		self:next()
		if self:isp(".") then fail(t.line, "new.target is not supported") end
		local callee = self:member_only()
		local args = if self:isp("(") then self:args() else {}
		e = { type = "New", callee = callee, args = args, line = t.line }
	else
		e = self:primary()
	end
	local chain = false
	while true do
		local n = self:peek()
		if n.k == "p" and n.v == "." then
			self:next()
			local nt = self:peek()
			if nt.k == "p" and nt.v == "#" then
				self:next()
				local pn = self:next()
				if pn.k ~= "id" then fail(pn.line, "Expected a private name after '#'") end
				e = { type = "Member", object = e, key = "#" .. pn.v, private = true, line = n.line }
				continue
			end
			if nt.k ~= "id" then fail(nt.line, "Expected a property name after '.'") end
			self:next()
			e = { type = "Member", object = e, key = nt.v, line = n.line }
		elseif n.k == "p" and n.v == "?." then
			self:next()
			chain = true
			if self:isp("(") then
				e = { type = "Call", callee = e, args = self:args(), optional = true, line = n.line }
			elseif self:isp("[") then
				self:next()
				local key = self:expression()
				self:expect("]")
				e = { type = "Member", object = e, key = key, computed = true, optional = true, line = n.line }
			else
				local nt = self:next()
				if nt.k ~= "id" then fail(nt.line, "Expected a property name after '?.'") end
				e = { type = "Member", object = e, key = nt.v, optional = true, line = n.line }
			end
		elseif n.k == "p" and n.v == "[" then
			self:next()
			local saved = self.no_in
			self.no_in = false
			local key = self:expression()
			self.no_in = saved
			self:expect("]")
			e = { type = "Member", object = e, key = key, computed = true, line = n.line }
		elseif n.k == "p" and n.v == "(" then
			e = { type = "Call", callee = e, args = self:args(), line = n.line }
		elseif n.k == "tpl" then
			fail(n.line, "Tagged templates are not supported")
		else
			break
		end
	end
	if chain then
		e = { type = "Chain", expr = e, line = e.line }
	end
	return e
end

-- The callee of `new`: a primary with members, no call.
function P:member_only()
	local e
	if self:is("new") then
		local line = self:next().line
		local callee = self:member_only()
		local args = if self:isp("(") then self:args() else {}
		e = { type = "New", callee = callee, args = args, line = line }
	else
		e = self:primary()
	end
	while true do
		local n = self:peek()
		if n.k == "p" and n.v == "." then
			self:next()
			local nt = self:next()
			if nt.k == "p" and nt.v == "#" then
				local pn = self:next()
				if pn.k ~= "id" then fail(pn.line, "Expected a private name after '#'") end
				e = { type = "Member", object = e, key = "#" .. pn.v, private = true, line = n.line }
				continue
			end
			if nt.k ~= "id" then fail(nt.line, "Expected a property name after '.'") end
			e = { type = "Member", object = e, key = nt.v, line = n.line }
		elseif n.k == "p" and n.v == "[" then
			self:next()
			local key = self:expression()
			self:expect("]")
			e = { type = "Member", object = e, key = key, computed = true, line = n.line }
		else
			return e
		end
	end
end

function P:primary()
	local t = self:next()
	local line = t.line
	if t.k == "num" then
		return { type = "Lit", value = t.v, line = line }
	elseif t.k == "re" then
		return { type = "Regex", pattern = t.v, flags = t.flags, line = line }
	elseif t.k == "str" then
		return { type = "Lit", value = t.v, line = line }
	elseif t.k == "tpl" then
		local exprs = {}
		for _, toks in t.exprs do
			local sub = parser(toks)
			sub.fns = self.fns
			local e = sub:expression()
			if sub:peek().k ~= "eof" then fail(sub:peek().line, "Unexpected " .. describe(sub:peek()) .. " in template") end
			self.fns = sub.fns
			table.insert(exprs, e)
		end
		return { type = "Template", strs = t.strs, exprs = exprs, line = line }
	elseif t.k == "id" then
		local v = t.v
		if v == "true" then return { type = "Lit", value = true, line = line } end
		if v == "false" then return { type = "Lit", value = false, line = line } end
		if v == "null" then return { type = "Null", line = line } end
		if v == "this" then return { type = "This", line = line } end
		if v == "function" then
			if self:isp("*") then fail(line, "Generators are not supported") end
			local name = nil
			if self:peek().k == "id" and not self:isp("(") then name = self:ident() end
			return self:func_rest(name, false, line)
		end
		if v == "class" then
			self.i -= 1
			return self:class_expr(false)
		end
		if v == "super" then
			if not (self:isp(".") or self:isp("[") or self:isp("(")) then fail(line, "'super' keyword unexpected here") end
			return { type = "Super", line = line }
		end
		if v == "import" then fail(line, UNSUPPORTED.import) end
		if RESERVED[v] then fail(line, "Unexpected '" .. v .. "'") end
		return { type = "Id", name = v, line = line }
	elseif t.k == "p" then
		local v = t.v
		if v == "(" then
			local saved = self.no_in
			self.no_in = false
			local e = self:expression()
			self.no_in = saved
			self:expect(")")
			return e
		elseif v == "[" then
			local elems = {}
			while not self:eat("]") do
				if self:isp(",") then
					self:next()
					table.insert(elems, false)
					continue
				end
				if self:eat("...") then
					table.insert(elems, { type = "Spread", arg = self:assign() })
				else
					table.insert(elems, self:assign())
				end
				if not self:isp("]") then self:expect(",") end
			end
			return { type = "Array", elems = elems, line = line }
		elseif v == "{" then
			local props = {}
			while not self:eat("}") do
				if self:eat("...") then
					table.insert(props, { kind = "spread", value = self:assign() })
				else
					local kt = self:peek()
					local accessor = nil
					if kt.k == "id" and (kt.v == "get" or kt.v == "set") and not (self:isp(":", 1) or self:isp("(", 1) or self:isp(",", 1) or self:isp("}", 1)) then
						accessor = kt.v
						self:next()
						kt = self:peek()
					end
					if kt.k == "id" and kt.v == "async" and not (self:isp(":", 1) or self:isp("(", 1) or self:isp(",", 1) or self:isp("}", 1)) then
						fail(kt.line, "Async functions are not supported")
					end
					if kt.k == "p" and kt.v == "*" then fail(kt.line, "Generators are not supported") end
					local key, computed
					if kt.k == "p" and kt.v == "[" then
						self:next()
						key = self:assign()
						computed = true
						self:expect("]")
					else
						key = self:prop_name()
					end
					if accessor then
						local f = self:func_rest(if computed then nil else tostring(key), false, kt.line)
						f.method = true
						table.insert(props, { kind = accessor, key = key, computed = computed, value = f })
					elseif self:eat(":") then
						table.insert(props, { kind = "init", key = key, computed = computed, value = self:assign() })
					elseif self:isp("(") then
						local f = self:func_rest(if computed then nil else tostring(key), false, kt.line)
						f.method = true
						table.insert(props, { kind = "init", key = key, computed = computed, value = f })
					else
						if computed or kt.k ~= "id" then fail(kt.line, "Expected ':' after property name") end
						local value = { type = "Id", name = key, line = kt.line }
						if self:isp("=") then
							-- shorthand with a default only exists in patterns
							self:next()
							value = { type = "Assign", op = "=", target = value, value = self:assign(), line = kt.line }
						end
						table.insert(props, { kind = "init", key = key, value = value })
					end
				end
				if not self:isp("}") then self:expect(",") end
			end
			return { type = "Object", props = props, line = line }
		elseif v == "/" or v == "/=" then
			fail(line, "Regular expressions are not supported in script nodes. Use string methods.")
		end
	end
	fail(line, "Unexpected " .. describe(t))
end

-- class [Name] [extends Expr] { members }
local function plain_next(self)
	return self:isp("(", 1) or self:isp("=", 1) or self:isp(";", 1) or self:isp("}", 1)
end
function P:class_expr(decl)
	local line = self:next().line
	local name = nil
	if self:peek().k == "id" and not self:is("extends") then name = self:ident() end
	if decl and not name then fail(line, "A class declaration needs a name") end
	local super = nil
	if self:is("extends") then
		self:next()
		super = self:call_member()
	end
	self:expect("{")
	local members, ctor = {}, nil
	while not self:eat("}") do
		if self:peek().k == "eof" then fail(line, "Unclosed class body") end
		if self:eat(";") then continue end
		local st = self:peek()
		local static = false
		if st.k == "id" and st.v == "static" and not plain_next(self) then
			self:next()
			static = true
			if self:isp("{") then fail(st.line, "Static blocks are not supported") end
		end
		local kind = "method"
		local kt = self:peek()
		if kt.k == "id" and (kt.v == "get" or kt.v == "set") and not plain_next(self) then
			kind = kt.v
			self:next()
		elseif kt.k == "id" and kt.v == "async" and not plain_next(self) then
			fail(kt.line, "Async functions are not supported")
		end
		if self:isp("*") then fail(kt.line, "Generators are not supported") end
		local at = self:peek()
		local key, computed, private
		if self:isp("[") then
			self:next()
			key = self:assign()
			computed = true
			self:expect("]")
		elseif self:isp("#") then
			self:next()
			local pn = self:next()
			if pn.k ~= "id" then fail(pn.line, "Expected a private name after '#'") end
			key = "#" .. pn.v
			private = true
		else
			key = self:prop_name()
		end
		if self:isp("(") then
			local f = self:func_rest(if computed then nil else tostring(key), false, at.line)
			f.method = true
			if kind == "method" and not static and not computed and not private and key == "constructor" then
				if ctor then fail(at.line, "A class may only have one constructor") end
				ctor = f
			else
				table.insert(members, { kind = kind, key = key, computed = computed, private = private, static = static, value = f, line = at.line })
			end
		else
			if kind ~= "method" then fail(at.line, "Expected '(' after the accessor name") end
			local value = nil
			if self:eat("=") then
				self.fns += 1
				value = self:assign()
			end
			self:semi()
			table.insert(members, { kind = "field", key = key, computed = computed, private = private, static = static, value = value, line = at.line })
		end
	end
	self.fns += 1
	return { type = "Class", name = name, super = super, ctor = ctor, members = members, line = line }
end

-- The whole script, as the body of a function (a top-level return ends it).
function M.parse(src)
	local toks = M.tokens(src)
	local p = parser(toks)
	return p:program()
end

return M
