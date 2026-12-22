--!strict
-- Arithmetic for the editor's number fields (lane 06, audit 036), as the format's
-- and Figma's fields take it: "120+8", "(1440 - 2*24) / 3", "50%" on a
-- percent field, "2^3", "min(320, 50*8)". A field can also start with an
-- operator to change what it shows: "*2" doubles, "/2" halves, "+8" adds,
-- "-=8" subtracts (a plain "-8" is minus eight). Units after a number (px,
-- pt, deg, °, and a final %) are read as plain numbers.
--
-- Nothing is ever run: the text is tokenised and folded by a small
-- recursive descent parser with a length and depth cap. A result has to be
-- finite; dividing by zero is an error, never a silent 0 or infinity.

local M = {}

M.MAX_LEN = 200
M.MAX_DEPTH = 32

local FUNCS: { [string]: { min: number, max: number, f: (args: { number }) -> number } } = {
	min = { min = 1, max = 16, f = function(a)
		return math.min(table.unpack(a))
	end },
	max = { min = 1, max = 16, f = function(a)
		return math.max(table.unpack(a))
	end },
	round = { min = 1, max = 1, f = function(a)
		return math.floor(a[1] + 0.5)
	end },
	floor = { min = 1, max = 1, f = function(a)
		return math.floor(a[1])
	end },
	ceil = { min = 1, max = 1, f = function(a)
		return math.ceil(a[1])
	end },
	abs = { min = 1, max = 1, f = function(a)
		return math.abs(a[1])
	end },
	sqrt = { min = 1, max = 1, f = function(a)
		if a[1] < 0 then
			error("square root of a negative number", 0)
		end
		return math.sqrt(a[1])
	end },
}
local CONSTS: { [string]: number } = { pi = math.pi }
local UNITS = { px = true, pt = true, deg = true }

type Tok = { t: string, v: any }

-- Tokens of `src`: numbers, operators, parentheses, commas, names.
local function lex(src: string): ({ Tok }?, string?)
	local out: { Tok } = {}
	local i, n = 1, #src
	while i <= n do
		local c = string.sub(src, i, i)
		if string.match(c, "%s") then
			i += 1
		elseif string.match(c, "[%d%.]") then
			local s, e = string.find(src, "^%d*%.?%d*", i)
			local num = string.sub(src, s :: number, e :: number)
			-- an exponent: 1e3, 2.5E-2
			local es, ee = string.find(src, "^[eE][%+%-]?%d+", (e :: number) + 1)
			if es then
				num ..= string.sub(src, es, ee :: number)
				e = ee
			end
			local v = tonumber(num)
			if v == nil then
				return nil, `“{num}” is not a number`
			end
			table.insert(out, { t = "num", v = v })
			i = (e :: number) + 1
			-- a unit right after the number reads as nothing
			local us, ue = string.find(src, "^%s*%a+", i)
			if us then
				local word = string.lower((string.gsub(string.sub(src, us, ue :: number), "^%s+", "")))
				if UNITS[word] then
					i = (ue :: number) + 1
				end
			end
		elseif (c == "x" or c == "X") and #out > 0 and (out[#out].t == "num" or out[#out].t == ")") and not string.match(string.sub(src, i + 1, i + 1), "[%a_]") then
			-- an x after a number is a multiply sign: "3x4", "(2+1) x 4"
			table.insert(out, { t = "*" })
			i += 1
		elseif string.match(c, "[%a_]") then
			local s, e = string.find(src, "^[%a_][%w_]*", i)
			table.insert(out, { t = "name", v = string.lower(string.sub(src, s :: number, e :: number)) })
			i = (e :: number) + 1
		elseif string.sub(src, i, i + #"×" - 1) == "×" then
			table.insert(out, { t = "*" })
			i += #"×"
		elseif string.sub(src, i, i + #"÷" - 1) == "÷" then
			table.insert(out, { t = "/" })
			i += #"÷"
		elseif string.sub(src, i, i + #"−" - 1) == "−" then
			table.insert(out, { t = "-" })
			i += #"−"
		elseif string.sub(src, i, i + #"°" - 1) == "°" then
			i += #"°"
		elseif string.match(c, "[%+%-%*/%%%^%(%),]") then
			table.insert(out, { t = c })
			i += 1
		else
			return nil, `“{c}” can't be used here`
		end
	end
	return out, nil
end

-- One expression from tokens, folded to its value.
local function parse(toks: { Tok }): (number?, string?)
	local pos = 1
	local depth = 0
	local function peek(): Tok?
		return toks[pos]
	end
	local function take(t: string): boolean
		local k = toks[pos]
		if k and k.t == t then
			pos += 1
			return true
		end
		return false
	end
	local expr: () -> number
	local function deeper()
		depth += 1
		if depth > M.MAX_DEPTH then
			error("too deeply nested", 0)
		end
	end
	local function primary(): number
		local k = peek()
		if k == nil then
			error("the expression ends too soon", 0)
		end
		if k.t == "num" then
			pos += 1
			return k.v
		elseif k.t == "(" then
			pos += 1
			deeper()
			local v = expr()
			depth -= 1
			if not take(")") then
				error("a “(” is not closed", 0)
			end
			return v
		elseif k.t == "name" then
			pos += 1
			local fn = FUNCS[k.v]
			if fn then
				if not take("(") then
					error(`{k.v} needs (…)`, 0)
				end
				deeper()
				local args = {}
				if not take(")") then
					repeat
						table.insert(args, expr())
					until not take(",")
					if not take(")") then
						error(`{k.v}( is not closed`, 0)
					end
				end
				depth -= 1
				if #args < fn.min or #args > fn.max then
					error(`{k.v} takes {if fn.min == fn.max then tostring(fn.min) else `{fn.min} to {fn.max}`} values`, 0)
				end
				return fn.f(args)
			end
			local c = CONSTS[k.v]
			if c then
				return c
			end
			error(`“{k.v}” is not a number`, 0)
		end
		error(`“{k.t}” is out of place`, 0)
	end
	-- unary signs, then powers: right to left and tighter than a sign on
	-- their left (-2^2 is -4, as in maths)
	local unary_power: () -> number
	local function power(): number
		local base = primary()
		if take("^") then
			deeper()
			local e = unary_power()
			depth -= 1
			return base ^ e
		end
		return base
	end
	unary_power = function(): number
		if take("-") then
			deeper()
			local v = -unary_power()
			depth -= 1
			return v
		elseif take("+") then
			deeper()
			local v = unary_power()
			depth -= 1
			return v
		end
		return power()
	end
	local function term(): number
		local v = unary_power()
		while true do
			local k = peek()
			if k and (k.t == "*" or k.t == "/" or k.t == "%") then
				pos += 1
				local r = unary_power()
				if k.t == "*" then
					v *= r
				elseif r == 0 then
					error(if k.t == "/" then "division by zero" else "remainder of a division by zero", 0)
				elseif k.t == "/" then
					v /= r
				else
					v = v - r * math.floor(v / r)
				end
			elseif k and (k.t == "(" or k.t == "name") then
				-- implied multiply: "2(3+4)", "2pi"
				v *= unary_power()
			else
				return v
			end
		end
	end
	expr = function(): number
		local v = term()
		while true do
			if take("+") then
				v += term()
			elseif take("-") then
				v -= term()
			else
				return v
			end
		end
	end
	local ok, res = pcall(expr)
	if not ok then
		return nil, tostring(res)
	end
	if pos <= #toks then
		local k = toks[pos]
		return nil, if k.t == ")" then "a “)” has no “(”" else `“{if k.t == "num" then tostring(k.v) elseif k.t == "name" then k.v else k.t}” is out of place`
	end
	return res :: number, nil
end

-- `text` as a number: (value, nil) or (nil, why). `current`: what the field
-- shows, for the relative forms ("*2", "+8", "-=4"); nil when the
-- selection's values differ (Mixed), where those are refused.
function M.eval(text: any, current: number?): (number?, string?)
	if type(text) ~= "string" then
		return nil, "type a number"
	end
	local s = string.gsub(string.gsub(text, "^%s+", ""), "%s+$", "")
	if s == "" then
		return nil, "type a number"
	end
	if #s > M.MAX_LEN then
		return nil, "the expression is too long"
	end
	if string.sub(s, 1, 1) == "=" then
		s = string.sub(s, 2)
	end
	-- a percent sign closing the whole field is its unit ("50%")
	s = string.gsub(s, "%%%s*$", "")
	-- relative to what the field shows: "+=8", "-=8", "*=2", "/=2", "*2",
	-- "/2", "+8"
	local rel_op: string? = nil
	local op2 = string.match(s, "^([%+%-%*/x×÷])=")
	if op2 then
		rel_op = op2
		s = string.sub(s, #op2 + 2)
	else
		local op1 = string.match(s, "^([%+%*/])")
		if op1 == nil and (string.sub(s, 1, #"×") == "×") then
			op1 = "×"
		elseif op1 == nil and (string.sub(s, 1, #"÷") == "÷") then
			op1 = "÷"
		end
		if op1 then
			rel_op = op1
			s = string.sub(s, #op1 + 1)
		end
	end
	local toks, err = lex(s)
	if not toks then
		return nil, err
	end
	if #toks == 0 then
		return nil, "type a number"
	end
	local v, perr = parse(toks)
	if v == nil then
		return nil, perr
	end
	if rel_op then
		if current == nil then
			return nil, "the selection has different values: type a number"
		end
		if rel_op == "+" then
			v = current + v
		elseif rel_op == "-" then
			v = current - v
		elseif rel_op == "*" or rel_op == "x" or rel_op == "×" then
			v = current * v
		else
			if v == 0 then
				return nil, "division by zero"
			end
			v = current / v
		end
	end
	if v ~= v or v == math.huge or v == -math.huge then
		return nil, "the result is not a finite number"
	end
	if math.abs(v) > 1e9 then
		return nil, "the result is too large"
	end
	-- (no -0 in a field)
	if v == 0 then
		v = 0
	end
	return v, nil
end

-- A number field refused `text` (`why`): the editor shows it (the
-- extension sets `M.on_refused` to a toast); silent without one.
M.on_refused = nil :: ((text: string, why: string) -> ())?
function M.refused(text: string, why: string)
	local f = M.on_refused
	if f then
		pcall(f, text, why)
	end
end

-- An absolute value only (no relative forms): for fields that also take a
-- variable name, where "$x" and plain names must stay names.
function M.number(text: any): number?
	if type(text) ~= "string" then
		return nil
	end
	local s = string.gsub(text, "^%s+", "")
	if string.match(s, "^[%*/]") or string.match(s, "^[%+%-%*/]=") then
		return nil
	end
	local v = M.eval(s, nil)
	return v
end

return M
