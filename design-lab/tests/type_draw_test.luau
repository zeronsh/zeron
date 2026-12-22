--!nonstrict
-- tab/type_draw.luau with a recording canvas: wrapping, justified lines,
-- underline and strikethrough rules, alignment and transforms.
local TD = require("../tab/type_draw")

local failures = 0
local function check(ok: any, what: string)
	if ok then
		print("ok   " .. what)
	else
		failures += 1
		print("FAIL " .. what)
	end
end

-- every character 0.5 em wide
local calls = {}
local c = {}
function c:measure_text(s: string, o: any): number
	return utf8.len(s) * (o.size or 14) * 0.5
end
function c:text(s: string, x: number, y: number, o: any)
	table.insert(calls, { "text", s, x, y, o })
end
function c:line(x1: number, y1: number, x2: number, y2: number, color: string, w: number)
	table.insert(calls, { "line", x1, y1, x2, y2, color, w })
end
local function opts(t, color, align, transform)
	return { font = t.font, size = t.size, color = color, align = align, transform = transform, width = t.wrap }
end
local ID = { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 }
local function near(a, b)
	return math.abs(a - b) < 1e-6
end

check(not TD.wanted({ s = "x" }) and not TD.wanted({ s = "x", align = "justify" }), "plain and unwrapped justified text use c:text")
check(TD.wanted({ under = true }) and TD.wanted({ strike = true }) and TD.wanted({ align = "justify", wrap = 100 }), "decorated or wrapped justified text is drawn here")
check(TD.text(c, { s = "x" }, { w = 10 }, ID, "#000", 0, opts) == false and #calls == 0, "not wanted: nothing drawn")

-- wrapping (size 10: 5 px a character, 5 px a space)
local t = { s = "aaa bbb ccc ddd", size = 10, wrap = 40, lh = 12 }
local ls = TD.lines(c, t)
check(#ls == 2 and ls[1].s == "aaa bbb" and ls[2].s == "ccc ddd", "greedy wrap: two lines")
check(ls[1].w == 35 and not ls[1].last and ls[2].last, "line widths and the paragraph's last line")
check(TD.lines(c, t) == ls, "lines are cached")
local long = TD.lines(c, { s = "abcdefghij", size = 10, wrap = 20 })
check(#long == 3 and long[1].s == "abcd" and long[2].s == "efgh" and long[3].s == "ij", "a word wider than the box breaks between characters")
local paras = TD.lines(c, { s = "aa bb\n\ncc", size = 10, wrap = 100 })
check(#paras == 3 and paras[2].s == "" and paras[1].last and paras[3].last, "paragraphs and empty lines kept")
local cjk = TD.lines(c, { s = "日本語テキスト", size = 10, wrap = 15 })
check(#cjk == 3 and cjk[1].s == "日本語", "multi-byte characters break whole")
local nowrap = TD.lines(c, { s = "one two", size = 10 })
check(#nowrap == 1 and nowrap[1].w == 35, "no wrap width: one line per paragraph")

-- slant (variable slnt axis): a per-line shear about the baseline
table.clear(calls)
local st = { s = "ab\ncd", size = 10, lh = 12, slant = -12 }
check(TD.wanted(st) and not TD.wanted({ s = "x", slant = 0 }), "slanted text is drawn here, upright isn't")
check(TD.text(c, st, { w = 40 }, ID, "#000", 0, opts), "slanted text drawn")
local sk = {}
for _, k in calls do
	if k[1] == "text" then
		table.insert(sk, k)
	end
end
local kk = math.tan(math.rad(12))
local m1, m2 = sk[1] and sk[1][5].transform, sk[2] and sk[2][5].transform
check(#sk == 2 and m1 and m2, "each line carries its own transform")
check(m1 and near(m1[3], -kk) and near(m1[5], kk * (sk[1][4] + 6 + 3.5)), "x' = x - k (y - baseline): leans right for negative slnt")
check(m2 and near(m2[5] - m1[5], kk * 12), "the second line shears about its own baseline")
check(TD.text(c, { s = "z", size = 10, slant = -200 }, { w = 40 }, ID, "#000", 0, opts) and near(calls[#calls][5].transform[3], -math.tan(math.rad(60))), "slant clamped to 60 degrees")

-- justified
table.clear(calls)
local jt = { s = "aaa bbb ccc ddd", size = 10, wrap = 40, lh = 12, align = "justify" }
check(TD.text(c, jt, { w = 40 }, ID, "#111", 5, opts), "justified text drawn")
local texts = {}
for _, k in calls do
	if k[1] == "text" then
		table.insert(texts, k)
	end
end
check(#texts == 3, "first line word by word, last line whole: " .. #texts)
check(texts[1][2] == "aaa" and near(texts[1][3], 0) and texts[2][2] == "bbb" and near(texts[2][3], 25), "words spread to the box's edges")
check(texts[3][2] == "ccc ddd" and near(texts[3][3], 0) and near(texts[3][4], 17), "the last line starts left, one line lower")
check(texts[1][5].align == "start" and texts[1][5].width == nil, "each piece set unwrapped from its own x")

-- underline and strikethrough, centred
table.clear(calls)
local ut = { s = "ab", size = 16, lh = 20, under = true, strike = true, align = "center" }
TD.text(c, ut, { w = 100 }, ID, "#f00", 0, opts)
local lines = {}
for _, k in calls do
	if k[1] == "line" then
		table.insert(lines, k)
	end
end
check(#lines == 2, "two rules")
local u, s = lines[1], lines[2]
check(near(u[2], 42) and near(u[4], 58), "rules span the centred ink: " .. u[2] .. "-" .. u[4])
check(near(u[3], 10 + 16 * 0.43) and near(s[3], 10 + 16 * 0.07), "underline below the middle, strike through it")
check(u[6] == "#f00" and near(u[7], 1), "rules in the text colour, size/16 thick")

-- right aligned, scaled and moved
table.clear(calls)
local M2 = { a = 2, b = 0, c = 0, d = 2, e = 100, f = 50 }
TD.text(c, { s = "abcd", size = 10, lh = 12, under = true, align = "right" }, { w = 60 }, M2, "#000", 0, opts)
local tx, ln = nil, nil
for _, k in calls do
	if k[1] == "text" then
		tx = k
	elseif k[1] == "line" then
		ln = k
	end
end
check(tx and near(tx[3], 40) and tx[5].transform ~= nil, "a transformed text sets in node space with the transform")
check(ln and near(ln[2], 180) and near(ln[4], 220) and near(ln[7], 1.5), "its rule maps to the canvas and scales")

TD.clear()
print(if failures == 0 then "type_draw: all passed" else `type_draw: {failures} failed`)
if failures > 0 then
	error("failures")
end
