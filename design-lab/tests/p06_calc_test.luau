-- Lane 06 (audit 036): number fields take arithmetic with parentheses,
-- several steps, units, functions and relative forms; bad input is refused
-- with a reason instead of committing a wrong value.
--   luau design-lab/tests/p06_calc_test.luau
local Calc = require("../overlay/tab/p06_calc")

local n = 0
local function near(a, b)
	return a ~= nil and math.abs(a - b) < 1e-9 * math.max(1, math.abs(b))
end
local function ok(src, want, current)
	local v, err = Calc.eval(src, current)
	assert(near(v, want), `{src} → {tostring(v)} ({tostring(err)}), want {want}`)
	n += 1
end
local function bad(src, current, part)
	local v, err = Calc.eval(src, current)
	assert(v == nil, `{src} should fail, gave {tostring(v)}`)
	assert(type(err) == "string" and err ~= "", `{src}: no reason`)
	if part then
		assert(string.find(err, part, 1, true), `{src}: reason "{err}" lacks "{part}"`)
	end
	n += 1
end

-- plain numbers and the old single operator
ok("120", 120)
ok(" 12.5 ", 12.5)
ok(".5", 0.5)
ok("120+8", 128)
ok("1e3", 1000)
ok("2.5E-1", 0.25)
-- several steps, precedence, parentheses
ok("1440 - 2*24", 1392)
ok("(1440 - 2*24) / 3", 464)
ok("((2))", 2)
ok("2*(3+4)*5", 70)
ok("10 - 4 - 3", 3)
ok("100/10/5", 2)
ok("7 % 3", 1)
ok("-7 % 3", 2)
ok("2^3^2", 512)
ok("-2^2", -4)
ok("2^-1", 0.5)
ok("--4", 4)
ok("-(3+4)", -7)
-- implied multiply and multiply signs
ok("2(3+4)", 14)
ok("3x4", 12)
ok("(2+1) x 4", 12)
ok("3×4", 12)
ok("12÷4", 3)
ok("10−4", 6)
-- units and functions
ok("120px + 8px", 128)
ok("12 pt", 12)
ok("45deg", 45)
ok("45°", 45)
ok("50%", 50)
ok("min(320, 50*8)", 320)
ok("max(1, 2, 3)", 3)
ok("round(2.5)", 3)
ok("floor(-1.5)", -2)
ok("ceil(1.2)", 2)
ok("abs(-3)", 3)
ok("sqrt(16)", 4)
ok("2pi", 2 * math.pi)
ok("=4*4", 16)
-- relative to the field's value
ok("*2", 200, 100)
ok("/4", 25, 100)
ok("+8", 108, 100)
ok("+=8", 108, 100)
ok("-=8", 92, 100)
ok("*=1.5", 150, 100)
ok("/=2", 50, 100)
ok("x=3", 300, 100)
ok("×2", 200, 100)
ok("-8", -8, 100) -- a plain minus is a negative number
ok("*(1+1)", 200, 100)
-- refused, with a reason
bad("", nil, "type a number")
bad("   ", nil)
bad("abc", nil, "abc")
bad("2+", nil, "too soon")
bad("(2+3", nil, "not closed")
bad("2+3)", nil, "no “(”")
bad("1/0", nil, "division by zero")
bad("1%0", nil, "division by zero")
bad("/0", 10, "division by zero")
bad("*2", nil, "different values")
bad("sqrt(-1)", nil, "negative")
bad("round(1,2)", nil, "takes 1")
bad("min()", nil, "takes")
bad("10^400", nil, "finite")
bad("1e12", nil, "too large")
bad("2 $ 3", nil, "$")
bad(string.rep("1+", 150) .. "1", nil, "too long")
bad(string.rep("(", 40) .. "1" .. string.rep(")", 40), nil, "nested")
bad(string.rep("-", 40) .. "1", nil, "nested")
bad("os.exit()", nil)
bad("1..2", nil, "out of place")
bad(nil, nil)

-- number(): absolute only, for fields that also take variable names
assert(Calc.number("8*2") == 16)
assert(Calc.number("space") == nil)
assert(Calc.number("*2") == nil)
assert(Calc.number("-=2") == nil)
assert(Calc.number("-2") == -2)
assert(Calc.number(12) == nil)
n += 6
-- no negative zero
local z = Calc.eval("-0")
assert(z == 0 and 1 / z > 0, "-0 is 0")
n += 1

print(`p06_calc_test: {n} checks passed`)
