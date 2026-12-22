--!nonstrict
-- SVG text into an editable Vu design (pure Luau, no engine dependencies).
--
--   local Svg = require("./svg")
--   local doc, warnings = Svg.fromSvg(text, opts?)
--
-- `doc` is `{ version = "1.0", children = { frame } }`: one top-level Frame
-- the size of the SVG's viewport (clipped, as SVG clips), holding native
-- layers: `<g>`, `<a>`, `<use>` and nested `<svg>` become Frames without a
-- layout (groups), `<rect>` a rectangle, `<circle>` / `<ellipse>` an
-- ellipse (turned with `rotation` when the transform turns them), and
-- everything else a `path` with its own `viewBox`. Transforms are folded
-- into the geometry; stroke widths scale with them. Fills and strokes keep
-- their colour, opacity (as alpha), linear and radial gradients, caps,
-- joins and dashes. `<text>` becomes text layers placed by their baseline.
--
-- On failure `doc` is nil and warnings[1] says why. Otherwise warnings list
-- what was approximated or left out, each kind once with a count.
--
-- Nothing is fetched, run or obeyed: no DTD or entity is expanded (only the
-- five XML entities and character references), only same-document `#id`
-- references are followed, `<script>`, `<image>`, `<foreignObject>`,
-- event attributes, external URLs and `@import` are ignored. Input size,
-- element count, nesting, path data, `<use>` expansion and output nodes
-- are capped.
--
-- opts:
--   name: string       the Frame's name (default: the SVG's <title>, or "SVG")
--   x, y: number       the Frame's place on the Canvas (default 0, 0)
--   idPrefix: string   ids are idPrefix .. n (default "svg")
--   taken: {[id]=true} | (id) -> boolean   ids already in use

local M = {}

M.LIMITS = {
	bytes = 8 * 1024 * 1024,
	elements = 50000,
	depth = 200, -- XML nesting
	groups = 40, -- Frames nested inside the top-level Frame (Vu allows 48)
	nodes = 10000, -- layers made
	pathNumbers = 200000, -- numbers in one path's data
	totalNumbers = 2000000,
	useDepth = 8,
	useCount = 2000,
	cssRules = 2000,
	refDepth = 16, -- gradient href chains
	attr = 1024 * 1024, -- one attribute value
	size = 100000, -- largest viewport side, px
}
local LIMITS = M.LIMITS

local BASELINE = 0.95 -- a text line's baseline below its top, × font size
local CHAR_W = 0.56 -- a character's average advance, × font size (estimates)
local KAPPA = 0.5522847498

-- ── warnings ────────────────────────────────────────────────────────────

local function warner()
	local self = { order = {}, counts = {} }
	function self.add(msg: string)
		local n = self.counts[msg]
		if n then
			self.counts[msg] = n + 1
		else
			self.counts[msg] = 1
			table.insert(self.order, msg)
		end
	end
	function self.list(first: string?): { string }
		local out = {}
		if first then
			table.insert(out, first)
		end
		for _, msg in self.order do
			local n = self.counts[msg]
			table.insert(out, if n > 1 then `{msg} ({n}×)` else msg)
		end
		return out
	end
	return self
end

local Fail = {}
local function fail(msg: string)
	error(setmetatable({ msg = msg }, Fail), 0)
end

-- ── numbers ─────────────────────────────────────────────────────────────

local function finite(v: number): boolean
	return v == v and v ~= math.huge and v ~= -math.huge
end

local function round(v: number, places: number?): number
	local m = 10 ^ (places or 3)
	local r = math.floor(v * m + 0.5) / m
	if r == 0 then
		return 0 -- no -0
	end
	return r
end

local function fmt(v: number): string
	local r = round(v, 3)
	if r == math.floor(r) and math.abs(r) < 1e15 then
		return string.format("%d", r)
	end
	local s = string.format("%.3f", r)
	s = string.gsub(s, "0+$", "")
	s = string.gsub(s, "%.$", "")
	return s
end

-- One number at `i` of `s` (SVG grammar: sign, digits, fraction, exponent),
-- and the index after it; nil when there is none.
local function scan_number(s: string, i: number): (number?, number)
	local j = i
	local c = string.byte(s, j)
	if c == 43 or c == 45 then -- + -
		j += 1
	end
	local digits = false
	while true do
		c = string.byte(s, j)
		if c and c >= 48 and c <= 57 then
			j += 1
			digits = true
		else
			break
		end
	end
	if c == 46 then -- .
		local k = j + 1
		local frac = false
		while true do
			local d = string.byte(s, k)
			if d and d >= 48 and d <= 57 then
				k += 1
				frac = true
			else
				break
			end
		end
		if frac or digits then
			j = k
			digits = digits or frac
		end
	end
	if not digits then
		return nil, i
	end
	c = string.byte(s, j)
	if c == 101 or c == 69 then -- e E
		local k = j + 1
		local d = string.byte(s, k)
		if d == 43 or d == 45 then
			k += 1
		end
		local exp = false
		while true do
			d = string.byte(s, k)
			if d and d >= 48 and d <= 57 then
				k += 1
				exp = true
			else
				break
			end
		end
		if exp then
			j = k
		end
	end
	local v = tonumber(string.sub(s, i, j - 1))
	if v == nil or not finite(v) then
		return nil, i
	end
	return v, j
end

local function skip_sep(s: string, i: number): number
	while true do
		local c = string.byte(s, i)
		if c == 32 or c == 9 or c == 10 or c == 13 or c == 12 or c == 44 then
			i += 1
		else
			return i
		end
	end
end

-- All numbers in a list ("1, 2 3e1-4"), up to `max`.
local function numbers(s: any, max: number?): { number }
	local out = {}
	if type(s) ~= "string" then
		return out
	end
	local i = skip_sep(s, 1)
	local cap = max or 4096
	while i <= #s and #out < cap do
		local v, j = scan_number(s, i)
		if not v then
			break
		end
		table.insert(out, v)
		i = skip_sep(s, j)
	end
	return out
end

local UNITS = { px = 1, pt = 4 / 3, pc = 16, mm = 96 / 25.4, cm = 96 / 2.54, ["in"] = 96, q = 96 / 101.6 }

-- A length in px: `ref` for percentages, `em` for em/ex. nil when unreadable.
local function length(s: any, ref: number?, em: number?): number?
	if type(s) == "number" then
		return s
	end
	if type(s) ~= "string" then
		return nil
	end
	local str = string.gsub(s, "^%s+", "")
	local v, j = scan_number(str, 1)
	if not v then
		return nil
	end
	local unit = string.lower((string.gsub(string.sub(str, j), "%s+$", "")))
	if unit == "" then
		return v
	elseif unit == "%" then
		return if ref then v * ref / 100 else nil
	elseif unit == "em" or unit == "rem" then
		return v * (em or 16)
	elseif unit == "ex" then
		return v * (em or 16) / 2
	end
	local k = UNITS[unit]
	return if k then v * k else nil
end

-- ── matrices {a, b, c, d, e, f} ─────────────────────────────────────────

local ID = { 1, 0, 0, 1, 0, 0 }

local function mul(m: { number }, n: { number }): { number }
	-- m ∘ n: n first
	return {
		m[1] * n[1] + m[3] * n[2],
		m[2] * n[1] + m[4] * n[2],
		m[1] * n[3] + m[3] * n[4],
		m[2] * n[3] + m[4] * n[4],
		m[1] * n[5] + m[3] * n[6] + m[5],
		m[2] * n[5] + m[4] * n[6] + m[6],
	}
end

local function apply(m: { number }, x: number, y: number): (number, number)
	return m[1] * x + m[3] * y + m[5], m[2] * x + m[4] * y + m[6]
end

local function det(m: { number }): number
	return m[1] * m[4] - m[2] * m[3]
end

local function scale_of(m: { number }): number
	return math.sqrt(math.abs(det(m)))
end

local function translate(x: number, y: number): { number }
	return { 1, 0, 0, 1, x, y }
end

local function parse_transform(s: any, warn: any): { number }
	local m = ID
	if type(s) ~= "string" then
		return m
	end
	for name, args in string.gmatch(s, "([%a]+)%s*(%b())") do
		local v = numbers(string.sub(args, 2, -2), 6)
		local t = nil
		name = string.lower(name)
		if name == "matrix" and #v == 6 then
			t = v
		elseif name == "translate" and #v >= 1 then
			t = translate(v[1], v[2] or 0)
		elseif name == "scale" and #v >= 1 then
			t = { v[1], 0, 0, v[2] or v[1], 0, 0 }
		elseif name == "rotate" and #v >= 1 then
			local a = math.rad(v[1])
			local r = { math.cos(a), math.sin(a), -math.sin(a), math.cos(a), 0, 0 }
			if #v >= 3 then
				t = mul(mul(translate(v[2], v[3]), r), translate(-v[2], -v[3]))
			else
				t = r
			end
		elseif name == "skewx" and #v >= 1 then
			t = { 1, 0, math.tan(math.rad(v[1])), 1, 0, 0 }
		elseif name == "skewy" and #v >= 1 then
			t = { 1, math.tan(math.rad(v[1])), 0, 1, 0, 0 }
		end
		if t then
			m = mul(m, t)
		else
			warn("a transform it couldn't read was ignored")
		end
	end
	return m
end

-- ── XML ─────────────────────────────────────────────────────────────────

local XML_ENT = { lt = "<", gt = ">", amp = "&", quot = '"', apos = "'" }

local function utf8_char(cp: number): string?
	if cp < 0 or cp > 0x10FFFF or (cp >= 0xD800 and cp <= 0xDFFF) or cp == 0 then
		return nil
	end
	return utf8.char(cp)
end

local function decode(s: string, W: any): string
	if not string.find(s, "&", 1, true) then
		return s
	end
	return (string.gsub(s, "&(#?[%w]+);", function(ent)
		local named = XML_ENT[ent]
		if named then
			return named
		end
		local cp
		if string.sub(ent, 1, 2) == "#x" or string.sub(ent, 1, 2) == "#X" then
			cp = tonumber(string.sub(ent, 3), 16)
		elseif string.sub(ent, 1, 1) == "#" then
			cp = tonumber(string.sub(ent, 2), 10)
		end
		local ch = if cp then utf8_char(cp) else nil
		if ch then
			return ch
		end
		W.add("entities other than the XML ones are not expanded")
		return nil
	end))
end

local function local_name(qname: string): (string?, string)
	local prefix, name = string.match(qname, "^([^:]+):(.+)$")
	if prefix then
		return prefix, name
	end
	return nil, qname
end

-- The element tree: { tag, attrs, children (elements, or strings for text) }.
local function parse_xml(text: string, W: any): any
	local pos = 1
	local n = #text
	local root = nil
	local stack = {}
	local count = 0
	local function top()
		return stack[#stack]
	end
	local function text_node(s: string)
		local t = top()
		if t and s ~= "" then
			table.insert(t.children, decode(s, W))
		end
	end
	while pos <= n do
		local lt = string.find(text, "<", pos, true)
		if not lt then
			local rest = string.sub(text, pos)
			if top() then
				fail("the SVG ends before its elements close")
			end
			if string.find(rest, "%S") then
				W.add("text after the SVG was ignored")
			end
			break
		end
		if lt > pos then
			text_node(string.sub(text, pos, lt - 1))
		end
		if string.sub(text, lt, lt + 3) == "<!--" then
			local e = string.find(text, "-->", lt + 4, true)
			if not e then
				fail("a comment never ends")
			end
			pos = e + 3
		elseif string.sub(text, lt, lt + 8) == "<![CDATA[" then
			local e = string.find(text, "]]>", lt + 9, true)
			if not e then
				fail("a CDATA section never ends")
			end
			local t = top()
			if t then
				table.insert(t.children, string.sub(text, lt + 9, e - 1))
			end
			pos = e + 3
		elseif string.sub(text, lt, lt + 1) == "<?" then
			local e = string.find(text, "?>", lt + 2, true)
			if not e then
				fail("a processing instruction never ends")
			end
			pos = e + 2
		elseif string.sub(text, lt, lt + 1) == "<!" then
			-- DOCTYPE (with or without an internal subset): skipped, never read
			local gt = string.find(text, ">", lt + 2, true)
			local br = string.find(text, "[", lt + 2, true)
			if not gt then
				fail("a declaration never ends")
			end
			if br and br < gt then
				local e = string.find(text, "]%s*>", br + 1)
				if not e then
					fail("a DOCTYPE never ends")
				end
				pos = (string.find(text, ">", e, true) :: number) + 1
				W.add("the DOCTYPE was ignored: no DTD or entity is read")
			else
				pos = gt + 1
			end
		elseif string.sub(text, lt, lt + 1) == "</" then
			local s, e, qname = string.find(text, "^</%s*([^%s>]+)%s*>", lt)
			if not s then
				fail("a closing tag is malformed")
			end
			local t = top()
			if not t or t.qname ~= qname then
				fail(`</{qname}> closes nothing open`)
			end
			table.remove(stack)
			pos = e + 1
			if #stack == 0 then
				local rest = string.sub(text, pos)
				-- only comments, PIs and whitespace may follow
				rest = string.gsub(rest, "<!%-%-.-%-%->", "")
				rest = string.gsub(rest, "<%?.-%?>", "")
				if string.find(rest, "%S") then
					W.add("content after the SVG was ignored")
				end
				break
			end
		else
			local s, e, qname = string.find(text, "^<([%a_:][%w_:%.%-]*)", lt)
			if not s then
				fail("a tag is malformed")
			end
			count += 1
			if count > LIMITS.elements then
				fail(`more than {LIMITS.elements} elements`)
			end
			local prefix, name = local_name(qname)
			local el = { qname = qname, tag = name, prefix = prefix, attrs = {}, children = {} }
			local i = e + 1
			local closed = false
			while true do
				local ws = string.match(text, "^%s*", i)
				i += #ws
				local c = string.sub(text, i, i)
				if c == ">" then
					i += 1
					break
				elseif c == "/" and string.sub(text, i + 1, i + 1) == ">" then
					i += 2
					closed = true
					break
				elseif c == "" then
					fail("a tag never ends")
				end
				local as, ae, aname = string.find(text, "^([%a_:][%w_:%.%-]*)%s*=%s*", i)
				if not as then
					fail(`<{qname}> has a malformed attribute`)
				end
				local q = string.sub(text, ae + 1, ae + 1)
				if q ~= '"' and q ~= "'" then
					fail(`<{qname}> has an unquoted attribute`)
				end
				local close = string.find(text, q, ae + 2, true)
				if not close then
					fail(`<{qname}> has an attribute that never ends`)
				end
				if close - ae - 2 > LIMITS.attr then
					fail("an attribute is too long")
				end
				local raw = string.sub(text, ae + 2, close - 1)
				if string.find(raw, "<", 1, true) then
					fail(`<{qname}> has "<" inside an attribute`)
				end
				el.attrs[aname] = decode(raw, W)
				i = close + 1
			end
			local parent = top()
			if parent then
				table.insert(parent.children, el)
			elseif root then
				fail("more than one root element")
			else
				root = el
			end
			if not closed then
				if #stack >= LIMITS.depth then
					fail(`elements nest more than {LIMITS.depth} deep`)
				end
				table.insert(stack, el)
			elseif not parent then
				break
			end
			pos = i
		end
	end
	if #stack > 0 then
		fail("the SVG ends before its elements close")
	end
	return root
end

-- ── colours ─────────────────────────────────────────────────────────────

local NAMED = {
	aliceblue = "f0f8ff", antiquewhite = "faebd7", aqua = "00ffff", aquamarine = "7fffd4", azure = "f0ffff",
	beige = "f5f5dc", bisque = "ffe4c4", black = "000000", blanchedalmond = "ffebcd", blue = "0000ff",
	blueviolet = "8a2be2", brown = "a52a2a", burlywood = "deb887", cadetblue = "5f9ea0", chartreuse = "7fff00",
	chocolate = "d2691e", coral = "ff7f50", cornflowerblue = "6495ed", cornsilk = "fff8dc", crimson = "dc143c",
	cyan = "00ffff", darkblue = "00008b", darkcyan = "008b8b", darkgoldenrod = "b8860b", darkgray = "a9a9a9",
	darkgreen = "006400", darkgrey = "a9a9a9", darkkhaki = "bdb76b", darkmagenta = "8b008b", darkolivegreen = "556b2f",
	darkorange = "ff8c00", darkorchid = "9932cc", darkred = "8b0000", darksalmon = "e9967a", darkseagreen = "8fbc8f",
	darkslateblue = "483d8b", darkslategray = "2f4f4f", darkslategrey = "2f4f4f", darkturquoise = "00ced1",
	darkviolet = "9400d3", deeppink = "ff1493", deepskyblue = "00bfff", dimgray = "696969", dimgrey = "696969",
	dodgerblue = "1e90ff", firebrick = "b22222", floralwhite = "fffaf0", forestgreen = "228b22", fuchsia = "ff00ff",
	gainsboro = "dcdcdc", ghostwhite = "f8f8ff", gold = "ffd700", goldenrod = "daa520", gray = "808080",
	grey = "808080", green = "008000", greenyellow = "adff2f", honeydew = "f0fff0", hotpink = "ff69b4",
	indianred = "cd5c5c", indigo = "4b0082", ivory = "fffff0", khaki = "f0e68c", lavender = "e6e6fa",
	lavenderblush = "fff0f5", lawngreen = "7cfc00", lemonchiffon = "fffacd", lightblue = "add8e6", lightcoral = "f08080",
	lightcyan = "e0ffff", lightgoldenrodyellow = "fafad2", lightgray = "d3d3d3", lightgreen = "90ee90",
	lightgrey = "d3d3d3", lightpink = "ffb6c1", lightsalmon = "ffa07a", lightseagreen = "20b2aa",
	lightskyblue = "87cefa", lightslategray = "778899", lightslategrey = "778899", lightsteelblue = "b0c4de",
	lightyellow = "ffffe0", lime = "00ff00", limegreen = "32cd32", linen = "faf0e6", magenta = "ff00ff",
	maroon = "800000", mediumaquamarine = "66cdaa", mediumblue = "0000cd", mediumorchid = "ba55d3",
	mediumpurple = "9370db", mediumseagreen = "3cb371", mediumslateblue = "7b68ee", mediumspringgreen = "00fa9a",
	mediumturquoise = "48d1cc", mediumvioletred = "c71585", midnightblue = "191970", mintcream = "f5fffa",
	mistyrose = "ffe4e1", moccasin = "ffe4b5", navajowhite = "ffdead", navy = "000080", oldlace = "fdf5e6",
	olive = "808000", olivedrab = "6b8e23", orange = "ffa500", orangered = "ff4500", orchid = "da70d6",
	palegoldenrod = "eee8aa", palegreen = "98fb98", paleturquoise = "afeeee", palevioletred = "db7093",
	papayawhip = "ffefd5", peachpuff = "ffdab9", peru = "cd853f", pink = "ffc0cb", plum = "dda0dd",
	powderblue = "b0e0e6", purple = "800080", rebeccapurple = "663399", red = "ff0000", rosybrown = "bc8f8f",
	royalblue = "4169e1", saddlebrown = "8b4513", salmon = "fa8072", sandybrown = "f4a460", seagreen = "2e8b57",
	seashell = "fff5ee", sienna = "a0522d", silver = "c0c0c0", skyblue = "87ceeb", slateblue = "6a5acd",
	slategray = "708090", slategrey = "708090", snow = "fffafa", springgreen = "00ff7f", steelblue = "4682b4",
	tan = "d2b48c", teal = "008080", thistle = "d8bfd8", tomato = "ff6347", turquoise = "40e0d0",
	violet = "ee82ee", wheat = "f5deb3", white = "ffffff", whitesmoke = "f5f5f5", yellow = "ffff00",
	yellowgreen = "9acd32",
}

local function clamp(v: number, lo: number, hi: number): number
	return if v < lo then lo elseif v > hi then hi else v
end

local function hue2rgb(p: number, q: number, t: number): number
	if t < 0 then
		t += 1
	elseif t > 1 then
		t -= 1
	end
	if t < 1 / 6 then
		return p + (q - p) * 6 * t
	elseif t < 1 / 2 then
		return q
	elseif t < 2 / 3 then
		return p + (q - p) * (2 / 3 - t) * 6
	end
	return p
end

local function channel_list(args: string): { string }
	local out = {}
	for part in string.gmatch((string.gsub(args, "/", " ")), "[^%s,]+") do
		table.insert(out, part)
	end
	return out
end

local function chan(s: string?, max: number): number?
	if not s then
		return nil
	end
	local v, j = scan_number(s, 1)
	if not v then
		return nil
	end
	if string.sub(s, j, j) == "%" then
		return clamp(v / 100, 0, 1)
	end
	return clamp(v / max, 0, 1)
end

-- A colour as { r, g, b, a } (0..1), "none", "current", or nil.
local function parse_color(s: any): any
	if type(s) ~= "string" then
		return nil
	end
	local v = string.lower((string.gsub(s, "^%s*(.-)%s*$", "%1")))
	if v == "none" then
		return "none"
	elseif v == "transparent" then
		return { 0, 0, 0, 0 }
	elseif v == "currentcolor" then
		return "current"
	end
	local hex = string.match(v, "^#(%x+)$")
	if hex then
		local function h(i, j)
			return tonumber(string.sub(hex, i, j), 16) / 255
		end
		local function h1(i)
			local d = string.sub(hex, i, i)
			return tonumber(d .. d, 16) / 255
		end
		if #hex == 3 then
			return { h1(1), h1(2), h1(3), 1 }
		elseif #hex == 4 then
			return { h1(1), h1(2), h1(3), h1(4) }
		elseif #hex == 6 then
			return { h(1, 2), h(3, 4), h(5, 6), 1 }
		elseif #hex == 8 then
			return { h(1, 2), h(3, 4), h(5, 6), h(7, 8) }
		end
		return nil
	end
	local fn, args = string.match(v, "^(%a+)%s*(%b())$")
	if fn then
		local p = channel_list(string.sub(args, 2, -2))
		if fn == "rgb" or fn == "rgba" then
			local r, g, b = chan(p[1], 255), chan(p[2], 255), chan(p[3], 255)
			if r and g and b then
				return { r, g, b, chan(p[4], 1) or 1 }
			end
		elseif fn == "hsl" or fn == "hsla" then
			local hv = p[1] and scan_number(p[1], 1)
			local sat, light = chan(p[2], 100), chan(p[3], 100)
			if hv and sat and light then
				local hh = (hv % 360) / 360
				local q = if light < 0.5 then light * (1 + sat) else light + sat - light * sat
				local pp = 2 * light - q
				return { hue2rgb(pp, q, hh + 1 / 3), hue2rgb(pp, q, hh), hue2rgb(pp, q, hh - 1 / 3), chan(p[4], 1) or 1 }
			end
		end
		return nil
	end
	local named = NAMED[v]
	if named then
		return { tonumber(string.sub(named, 1, 2), 16) / 255, tonumber(string.sub(named, 3, 4), 16) / 255, tonumber(string.sub(named, 5, 6), 16) / 255, 1 }
	end
	return nil
end

local function hex_of(c: { number }, opacity: number?): string
	local a = clamp(c[4] * (opacity or 1), 0, 1)
	local function b(x)
		return math.floor(clamp(x, 0, 1) * 255 + 0.5)
	end
	if b(a) == 255 then
		return string.format("#%02X%02X%02X", b(c[1]), b(c[2]), b(c[3]))
	end
	return string.format("#%02X%02X%02X%02X", b(c[1]), b(c[2]), b(c[3]), b(a))
end

-- ── CSS (<style> and style="") ──────────────────────────────────────────

local function declarations(s: string): { [string]: string }
	local out = {}
	s = string.gsub(s, "/%*.-%*/", "")
	for decl in string.gmatch(s, "[^;]+") do
		local k, v = string.match(decl, "^%s*([%w%-]+)%s*:%s*(.-)%s*$")
		if k and v and v ~= "" then
			v = string.gsub(v, "%s*!%s*important%s*$", "")
			out[string.lower(k)] = v
		end
	end
	return out
end

-- Simple selectors only: `tag`, `.class`, `#id`, `*` and compounds of them.
local function parse_selector(s: string): any?
	s = string.gsub(s, "^%s*(.-)%s*$", "%1")
	if s == "" or string.find(s, "[%s>+~%[:]") then
		return nil
	end
	local sel = { classes = {} }
	local i = 1
	local tag = string.match(s, "^[%a_][%w_%-]*", i)
	if tag then
		sel.tag = string.lower(tag)
		i += #tag
	elseif string.sub(s, 1, 1) == "*" then
		i += 1
	end
	while i <= #s do
		local c = string.sub(s, i, i)
		local word = string.match(s, "^[%w_%-]+", i + 1)
		if not word or (c ~= "." and c ~= "#") then
			return nil
		end
		if c == "." then
			table.insert(sel.classes, word)
		else
			if sel.id and sel.id ~= word then
				return nil
			end
			sel.id = word
		end
		i += 1 + #word
	end
	sel.spec = (if sel.id then 10000 else 0) + #sel.classes * 100 + (if sel.tag then 1 else 0)
	return sel
end

local function parse_css(text: string, rules: { any }, W: any)
	text = string.gsub(text, "/%*.-%*/", "")
	local i = 1
	while i <= #text do
		local open = string.find(text, "{", i, true)
		if not open then
			break
		end
		local head = string.gsub(string.sub(text, i, open - 1), "^%s*(.-)%s*$", "%1")
		-- the block, with nested braces (@media) balanced
		local depth, j = 1, open + 1
		while j <= #text and depth > 0 do
			local c = string.sub(text, j, j)
			if c == "{" then
				depth += 1
			elseif c == "}" then
				depth -= 1
			end
			j += 1
		end
		local body = string.sub(text, open + 1, j - 2)
		-- statements like @import end with ";" before the block
		while true do
			local at, semi = string.match(head, "^(@[%w%-]+[^;{]*);(.*)$")
			if not at then
				break
			end
			if string.find(string.lower(at), "^@import") then
				W.add("CSS @import was ignored")
			end
			head = string.gsub(semi, "^%s*", "")
		end
		if string.sub(head, 1, 1) == "@" then
			W.add("CSS at-rules (@media, @font-face, …) were ignored")
		else
			local decls = declarations(body)
			for part in string.gmatch(head, "[^,]+") do
				local sel = parse_selector(part)
				if sel then
					if #rules >= LIMITS.cssRules then
						W.add(`only the first {LIMITS.cssRules} CSS rules were read`)
						return
					end
					table.insert(rules, { sel = sel, decls = decls, order = #rules + 1 })
				else
					W.add("CSS selectors other than tag, .class and #id were ignored")
				end
			end
		end
		i = j
	end
	-- a trailing @import with no block
	if string.find(string.lower(text), "@import", 1, true) then
		W.add("CSS @import was ignored")
	end
end

local function matches(sel: any, el: any): boolean
	if sel.tag and sel.tag ~= string.lower(el.tag) then
		return false
	end
	if sel.id and el.attrs.id ~= sel.id then
		return false
	end
	if #sel.classes > 0 then
		local cls = el.attrs.class
		if type(cls) ~= "string" then
			return false
		end
		local have = {}
		for c in string.gmatch(cls, "%S+") do
			have[c] = true
		end
		for _, c in sel.classes do
			if not have[c] then
				return false
			end
		end
	end
	return true
end

-- ── computed style ──────────────────────────────────────────────────────

local PROPS = {
	"fill", "fill-opacity", "fill-rule", "stroke", "stroke-width", "stroke-opacity", "stroke-linecap",
	"stroke-linejoin", "stroke-dasharray", "stroke-dashoffset", "opacity", "display", "visibility", "color",
	"font-family", "font-size", "font-weight", "font-style", "letter-spacing", "text-anchor", "text-decoration",
	"stop-color", "stop-opacity", "vector-effect", "clip-path", "mask", "filter", "marker-start", "marker-mid",
	"marker-end", "marker",
}
local IS_PROP = {}
for _, p in PROPS do
	IS_PROP[p] = true
end

local INHERITED = {
	fill = true, ["fill-opacity"] = true, ["fill-rule"] = true, stroke = true, ["stroke-width"] = true,
	["stroke-opacity"] = true, ["stroke-linecap"] = true, ["stroke-linejoin"] = true, ["stroke-dasharray"] = true,
	["stroke-dashoffset"] = true, visibility = true, color = true, ["font-family"] = true, ["font-size"] = true,
	["font-weight"] = true, ["font-style"] = true, ["letter-spacing"] = true, ["text-anchor"] = true,
	["text-decoration"] = true,
}

local ROOT_STYLE = {
	fill = "black", ["fill-opacity"] = "1", stroke = "none", ["stroke-width"] = "1", ["stroke-opacity"] = "1",
	color = "black", ["font-size"] = 16, ["font-weight"] = "400", visibility = "visible", ["text-anchor"] = "start",
}

-- The element's style from its parent's: presentation attributes, then
-- matching <style> rules by specificity, then style="".
local function computed(el: any, parent: any, rules: { any }): any
	local st = {}
	for k, v in parent do
		if INHERITED[k] then
			st[k] = v
		end
	end
	local own = {}
	for k, v in el.attrs do
		if IS_PROP[k] then
			own[k] = v
		end
	end
	if #rules > 0 then
		local hit = {}
		for _, r in rules do
			if matches(r.sel, el) then
				table.insert(hit, r)
			end
		end
		table.sort(hit, function(a, b)
			if a.sel.spec ~= b.sel.spec then
				return a.sel.spec < b.sel.spec
			end
			return a.order < b.order
		end)
		for _, r in hit do
			for k, v in r.decls do
				if IS_PROP[k] then
					own[k] = v
				end
			end
		end
	end
	if type(el.attrs.style) == "string" then
		for k, v in declarations(el.attrs.style) do
			if IS_PROP[k] then
				own[k] = v
			end
		end
	end
	for k, v in own do
		if v == "inherit" then
			st[k] = parent[k]
		elseif k == "font-size" then
			local px = length(v, parent["font-size"], parent["font-size"])
			if px and px > 0 then
				st[k] = px
			end
		else
			st[k] = v
		end
	end
	return st
end

-- ── path data ───────────────────────────────────────────────────────────

-- Segments: { "M", x, y } { "L", x, y } { "C", x1, y1, x2, y2, x, y }
-- { "Q", x1, y1, x, y } { "Z" }, all absolute.

local function arc_to_cubics(out: { any }, x1: number, y1: number, rx: number, ry: number, phi: number, fa: boolean, fs: boolean, x2: number, y2: number)
	if x1 == x2 and y1 == y2 then
		return
	end
	rx, ry = math.abs(rx), math.abs(ry)
	if rx < 1e-9 or ry < 1e-9 then
		table.insert(out, { "L", x2, y2 })
		return
	end
	local cp, sp = math.cos(math.rad(phi)), math.sin(math.rad(phi))
	local dx2, dy2 = (x1 - x2) / 2, (y1 - y2) / 2
	local x1p = cp * dx2 + sp * dy2
	local y1p = -sp * dx2 + cp * dy2
	local lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry)
	if lambda > 1 then
		local s = math.sqrt(lambda)
		rx *= s
		ry *= s
	end
	local rx2, ry2 = rx * rx, ry * ry
	local num = rx2 * ry2 - rx2 * y1p * y1p - ry2 * x1p * x1p
	local den = rx2 * y1p * y1p + ry2 * x1p * x1p
	local coef = if den > 0 then math.sqrt(math.max(0, num / den)) else 0
	if fa == fs then
		coef = -coef
	end
	local cxp = coef * rx * y1p / ry
	local cyp = -coef * ry * x1p / rx
	local cx = cp * cxp - sp * cyp + (x1 + x2) / 2
	local cy = sp * cxp + cp * cyp + (y1 + y2) / 2
	local function angle(ux, uy, vx, vy)
		return math.atan2(ux * vy - uy * vx, ux * vx + uy * vy)
	end
	local ux, uy = (x1p - cxp) / rx, (y1p - cyp) / ry
	local vx, vy = (-x1p - cxp) / rx, (-y1p - cyp) / ry
	local t1 = angle(1, 0, ux, uy)
	local dt = angle(ux, uy, vx, vy)
	if not fs and dt > 0 then
		dt -= 2 * math.pi
	elseif fs and dt < 0 then
		dt += 2 * math.pi
	end
	local n = math.max(1, math.ceil(math.abs(dt) / (math.pi / 2) - 1e-9))
	local d = dt / n
	local t = 4 / 3 * math.tan(d / 4)
	local function map(u, v)
		return cx + rx * u * cp - ry * v * sp, cy + rx * u * sp + ry * v * cp
	end
	for i = 0, n - 1 do
		local a, b = t1 + i * d, t1 + (i + 1) * d
		local ca, sa, cb, sb = math.cos(a), math.sin(a), math.cos(b), math.sin(b)
		local p1x, p1y = map(ca - t * sa, sa + t * ca)
		local p2x, p2y = map(cb + t * sb, sb - t * cb)
		local ex, ey = map(cb, sb)
		if i == n - 1 then
			ex, ey = x2, y2
		end
		table.insert(out, { "C", p1x, p1y, p2x, p2y, ex, ey })
	end
end

local ARGS = { m = 2, l = 2, h = 1, v = 1, c = 6, s = 4, q = 4, t = 2, a = 7, z = 0 }

-- Path data into absolute segments; stops at the first error, as SVG does.
local function parse_path(d: string, W: any, budget: any): { any }
	local out = {}
	local i = skip_sep(d, 1)
	local cmd = nil
	local cx, cy, sx, sy = 0, 0, 0, 0
	local lc2x, lc2y, lq1x, lq1y = nil, nil, nil, nil
	local prev = nil
	local count = 0
	local function bad()
		W.add("path data with an error was drawn up to the error")
	end
	while i <= #d do
		local c = string.sub(d, i, i)
		local lower = string.lower(c)
		if ARGS[lower] then
			cmd = c
			i = skip_sep(d, i + 1)
			if lower == "z" then
				table.insert(out, { "Z" })
				cx, cy = sx, sy
				prev = "z"
				lc2x, lq1x = nil, nil
				-- several Z in a row, or Z then numbers (an error)
				continue
			end
		elseif cmd == nil or string.lower(cmd) == "z" then
			bad()
			break
		end
		local lo = string.lower(cmd :: string)
		local rel = cmd ~= string.upper(cmd :: string)
		local nargs = ARGS[lo]
		local v = table.create(nargs)
		local okay = true
		for k = 1, nargs do
			local num, j
			if lo == "a" and (k == 4 or k == 5) then
				local f = string.sub(d, i, i)
				if f == "0" or f == "1" then
					num, j = (if f == "1" then 1 else 0), i + 1
				end
			else
				num, j = scan_number(d, i)
			end
			if num == nil then
				okay = false
				break
			end
			v[k] = num
			i = skip_sep(d, j)
		end
		if not okay then
			bad()
			break
		end
		count += nargs
		budget.n += nargs
		if count > LIMITS.pathNumbers or budget.n > LIMITS.totalNumbers then
			W.add("path data past the size limit was cut")
			break
		end
		local ox, oy = if rel then cx else 0, if rel then cy else 0
		if lo == "m" then
			cx, cy = v[1] + ox, v[2] + oy
			sx, sy = cx, cy
			table.insert(out, { "M", cx, cy })
			-- further pairs are line-tos
			cmd = if rel then "l" else "L"
			lc2x, lq1x = nil, nil
		elseif lo == "l" then
			cx, cy = v[1] + ox, v[2] + oy
			table.insert(out, { "L", cx, cy })
			lc2x, lq1x = nil, nil
		elseif lo == "h" then
			cx = v[1] + ox
			table.insert(out, { "L", cx, cy })
			lc2x, lq1x = nil, nil
		elseif lo == "v" then
			cy = v[1] + oy
			table.insert(out, { "L", cx, cy })
			lc2x, lq1x = nil, nil
		elseif lo == "c" then
			local x1, y1, x2, y2, x, y = v[1] + ox, v[2] + oy, v[3] + ox, v[4] + oy, v[5] + ox, v[6] + oy
			table.insert(out, { "C", x1, y1, x2, y2, x, y })
			lc2x, lc2y, lq1x = x2, y2, nil
			cx, cy = x, y
		elseif lo == "s" then
			local x1, y1 = cx, cy
			if lc2x and (prev == "c" or prev == "s") then
				x1, y1 = 2 * cx - lc2x, 2 * cy - lc2y
			end
			local x2, y2, x, y = v[1] + ox, v[2] + oy, v[3] + ox, v[4] + oy
			table.insert(out, { "C", x1, y1, x2, y2, x, y })
			lc2x, lc2y, lq1x = x2, y2, nil
			cx, cy = x, y
		elseif lo == "q" then
			local x1, y1, x, y = v[1] + ox, v[2] + oy, v[3] + ox, v[4] + oy
			table.insert(out, { "Q", x1, y1, x, y })
			lq1x, lq1y, lc2x = x1, y1, nil
			cx, cy = x, y
		elseif lo == "t" then
			local x1, y1 = cx, cy
			if lq1x and (prev == "q" or prev == "t") then
				x1, y1 = 2 * cx - lq1x, 2 * cy - lq1y
			end
			local x, y = v[1] + ox, v[2] + oy
			table.insert(out, { "Q", x1, y1, x, y })
			lq1x, lq1y, lc2x = x1, y1, nil
			cx, cy = x, y
		elseif lo == "a" then
			local x, y = v[6] + ox, v[7] + oy
			arc_to_cubics(out, cx, cy, v[1], v[2], v[3], v[4] ~= 0, v[5] ~= 0, x, y)
			cx, cy = x, y
			lc2x, lq1x = nil, nil
		end
		prev = lo
		-- a path must start with a move-to
		if out[1] and out[1][1] ~= "M" then
			bad()
			return {}
		end
	end
	return out
end

local function transform_segments(segs: { any }, m: { number }): { any }
	local out = table.create(#segs)
	for _, s in segs do
		local t = { s[1] }
		for k = 2, #s, 2 do
			local x, y = apply(m, s[k], s[k + 1])
			t[k], t[k + 1] = x, y
		end
		table.insert(out, t)
	end
	return out
end

-- Bounding box of segments (exact for curves): minx, miny, maxx, maxy.
local function seg_bounds(segs: { any }): (number, number, number, number)
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	local function add(x, y)
		if x < x0 then
			x0 = x
		end
		if x > x1 then
			x1 = x
		end
		if y < y0 then
			y0 = y
		end
		if y > y1 then
			y1 = y
		end
	end
	local px, py = 0, 0
	local function roots_cubic(p0, p1, p2, p3, f)
		local a = p3 - 3 * p2 + 3 * p1 - p0
		local b = 2 * (p2 - 2 * p1 + p0)
		local c = p1 - p0
		if math.abs(a) < 1e-12 then
			if math.abs(b) > 1e-12 then
				f(-c / b)
			end
			return
		end
		local disc = b * b - 4 * a * c
		if disc < 0 then
			return
		end
		local sq = math.sqrt(disc)
		f((-b + sq) / (2 * a))
		f((-b - sq) / (2 * a))
	end
	for _, s in segs do
		local op = s[1]
		if op == "M" or op == "L" then
			add(s[2], s[3])
			px, py = s[2], s[3]
		elseif op == "C" then
			local ax, ay, bx, by, cx2, cy2, dx, dy = px, py, s[2], s[3], s[4], s[5], s[6], s[7]
			add(dx, dy)
			local function at(t)
				if t > 0 and t < 1 then
					local u = 1 - t
					add(
						u * u * u * ax + 3 * u * u * t * bx + 3 * u * t * t * cx2 + t * t * t * dx,
						u * u * u * ay + 3 * u * u * t * by + 3 * u * t * t * cy2 + t * t * t * dy
					)
				end
			end
			roots_cubic(ax, bx, cx2, dx, at)
			roots_cubic(ay, by, cy2, dy, at)
			px, py = dx, dy
		elseif op == "Q" then
			local ax, ay, bx, by, cx2, cy2 = px, py, s[2], s[3], s[4], s[5]
			add(cx2, cy2)
			local function at(t)
				if t > 0 and t < 1 then
					local u = 1 - t
					add(u * u * ax + 2 * u * t * bx + t * t * cx2, u * u * ay + 2 * u * t * by + t * t * cy2)
				end
			end
			local dxn = ax - 2 * bx + cx2
			if math.abs(dxn) > 1e-12 then
				at((ax - bx) / dxn)
			end
			local dyn = ay - 2 * by + cy2
			if math.abs(dyn) > 1e-12 then
				at((ay - by) / dyn)
			end
			px, py = cx2, cy2
		end
	end
	return x0, y0, x1, y1
end

local function geometry(segs: { any }): string
	local parts = table.create(#segs)
	for _, s in segs do
		local p = { s[1] }
		for k = 2, #s do
			p[k] = fmt(s[k])
		end
		table.insert(parts, table.concat(p, " "))
	end
	return table.concat(parts, " ")
end

local function segs_finite(segs: { any }): boolean
	for _, s in segs do
		for k = 2, #s do
			if not finite(s[k]) or math.abs(s[k]) > 1e9 then
				return false
			end
		end
	end
	return true
end

-- Has it anything to draw (more than a lone move-to)?
local function drawable(segs: { any }): boolean
	for _, s in segs do
		if s[1] ~= "M" and s[1] ~= "Z" then
			return true
		end
	end
	return false
end

local function rect_segs(x: number, y: number, w: number, h: number, rx: number, ry: number): { any }
	if rx <= 0 or ry <= 0 then
		return { { "M", x, y }, { "L", x + w, y }, { "L", x + w, y + h }, { "L", x, y + h }, { "Z" } }
	end
	local kx, ky = rx * KAPPA, ry * KAPPA
	return {
		{ "M", x + rx, y },
		{ "L", x + w - rx, y },
		{ "C", x + w - rx + kx, y, x + w, y + ry - ky, x + w, y + ry },
		{ "L", x + w, y + h - ry },
		{ "C", x + w, y + h - ry + ky, x + w - rx + kx, y + h, x + w - rx, y + h },
		{ "L", x + rx, y + h },
		{ "C", x + rx - kx, y + h, x, y + h - ry + ky, x, y + h - ry },
		{ "L", x, y + ry },
		{ "C", x, y + ry - ky, x + rx - kx, y, x + rx, y },
		{ "Z" },
	}
end

local function ellipse_segs(cx: number, cy: number, rx: number, ry: number): { any }
	local kx, ky = rx * KAPPA, ry * KAPPA
	return {
		{ "M", cx + rx, cy },
		{ "C", cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry },
		{ "C", cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy },
		{ "C", cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry },
		{ "C", cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy },
		{ "Z" },
	}
end

-- ── the importer ────────────────────────────────────────────────────────

local Imp = {}
Imp.__index = Imp

function Imp:new_id(): string
	while true do
		self.next_id += 1
		local id = self.prefix .. tostring(self.next_id)
		if not self.taken(id) then
			return id
		end
	end
end

function Imp:budget_node()
	self.made += 1
	if self.made > LIMITS.nodes then
		fail(`the SVG makes more than {LIMITS.nodes} layers`)
	end
end

local GENERIC = { rect = "Rectangle", circle = "Circle", ellipse = "Ellipse", line = "Line", polyline = "Polyline", polygon = "Polygon", path = "Path", text = "Text", g = "Group", a = "Link", use = "Use", svg = "SVG", switch = "Group", symbol = "Symbol", tspan = "Text" }

local function clean_name(s: any): string?
	if type(s) ~= "string" then
		return nil
	end
	s = string.gsub(s, "[%c]", " ")
	s = string.gsub(s, "^%s*(.-)%s*$", "%1")
	if s == "" then
		return nil
	end
	if #s > 64 then
		s = string.sub(s, 1, 64)
		-- don't cut a UTF-8 character in half
		while #s > 0 and not utf8.len(s) do
			s = string.sub(s, 1, -2)
		end
	end
	return s
end

function Imp:name_of(el: any): string
	local label = el.attrs["inkscape:label"]
	local n = clean_name(label) or clean_name(el.attrs.id)
	if not n then
		for _, c in el.children do
			if type(c) == "table" and c.tag == "title" then
				n = clean_name(self:text_of(c))
				break
			end
		end
	end
	return n or GENERIC[el.tag] or "Layer"
end

function Imp:text_of(el: any): string
	local parts = {}
	local function walk(e)
		for _, c in e.children do
			if type(c) == "string" then
				table.insert(parts, c)
			elseif type(c) == "table" then
				walk(c)
			end
		end
	end
	walk(el)
	return table.concat(parts)
end

-- id → element, over the whole tree (for #id references).
function Imp:index(el: any)
	local id = el.attrs.id
	if type(id) == "string" and self.ids[id] == nil then
		self.ids[id] = el
	end
	for _, c in el.children do
		if type(c) == "table" then
			self:index(c)
		end
	end
end

function Imp:href(el: any): any?
	local h = el.attrs.href or el.attrs["xlink:href"]
	if h == nil then
		return nil
	end
	if not string.match(h, "^%s*#") then
		self.W.add("references outside the document (URLs, files) were ignored")
		return nil
	end
	local id = string.match(h, "^%s*#([^%s]+)%s*$")
	return if id then self.ids[id] else nil
end

-- ── paints ──

-- A gradient attribute, followed through href chains.
function Imp:grad_attr(g: any, key: string): any
	local seen = {}
	local e = g
	for _ = 1, LIMITS.refDepth do
		if e == nil or seen[e] then
			return nil
		end
		seen[e] = true
		local v = e.attrs[key]
		if v ~= nil then
			return v
		end
		e = self:href(e)
		if e and e.tag ~= "linearGradient" and e.tag ~= "radialGradient" then
			return nil
		end
	end
	return nil
end

function Imp:grad_stops(g: any): { any }
	local seen = {}
	local e = g
	for _ = 1, LIMITS.refDepth do
		if e == nil or seen[e] then
			break
		end
		seen[e] = true
		local stops = {}
		for _, c in e.children do
			if type(c) == "table" and c.tag == "stop" then
				table.insert(stops, c)
			end
		end
		if #stops > 0 then
			local out = {}
			local last = 0
			for _, s in stops do
				local st = computed(s, ROOT_STYLE, self.rules)
				local off = s.attrs.offset
				local pos = 0
				if type(off) == "string" then
					local v = scan_number((string.gsub(off, "^%s+", "")), 1)
					if v then
						pos = if string.find(off, "%%") then v / 100 else v
					end
				end
				pos = clamp(pos, 0, 1)
				if pos < last then
					pos = last
				end
				last = pos
				local col = parse_color(st["stop-color"] or "black")
				if col == "current" then
					col = parse_color(st.color or "black")
				end
				if type(col) ~= "table" then
					col = { 0, 0, 0, 1 }
				end
				local op = tonumber(st["stop-opacity"] or "1") or 1
				table.insert(out, { color = hex_of(col, clamp(op, 0, 1)), position = round(pos, 4) })
			end
			return out
		end
		e = self:href(e)
	end
	return {}
end

-- A Vu gradient paint for gradient element `g` on a layer.
-- `ctm`: the layer's local → Canvas transform; `lb`: its local bounding
-- box {x, y, w, h}; `frame`: the layer's own box on the Canvas as
-- { ox, oy, ux, uy, vx, vy, w, h } (origin, unit width and height axes).
function Imp:gradient(g: any, ctm: { number }, lb: any, frame: any, opacity: number): any?
	local stops = self:grad_stops(g)
	if #stops == 0 then
		return nil
	end
	if #stops == 1 then
		return { type = "color", color = stops[1].color, opacity = if opacity < 1 then round(opacity, 4) else nil }
	end
	local units = self:grad_attr(g, "gradientUnits")
	local obb = units ~= "userSpaceOnUse"
	local gt = parse_transform(self:grad_attr(g, "gradientTransform"), self.W.add)
	local m
	if obb then
		if lb.w <= 0 or lb.h <= 0 then
			return nil -- no box to put an objectBoundingBox gradient in
		end
		m = mul(mul(ctm, { lb.w, 0, 0, lb.h, lb.x, lb.y }), gt)
	else
		m = mul(ctm, gt)
	end
	local vw, vh = self.vw, self.vh
	local function coord(key: string, default: string, ref: number): number
		local v = self:grad_attr(g, key) or default
		if obb then
			local n = scan_number((string.gsub(v, "^%s+", "")), 1)
			if not n then
				n = scan_number(default, 1) or 0
			end
			return if string.find(v, "%%") then n / 100 else n
		end
		return length(v, ref, 16) or length(default, ref, 16) or 0
	end
	local function norm(x: number, y: number): (number, number)
		local dx, dy = x - frame.ox, y - frame.oy
		return (dx * frame.ux + dy * frame.uy) / frame.w, (dx * frame.vx + dy * frame.vy) / frame.h
	end
	local paint: any = { type = "gradient", colors = stops }
	if g.tag == "linearGradient" then
		local x1, y1 = coord("x1", "0%", vw), coord("y1", "0%", vh)
		local x2, y2 = coord("x2", "100%", vw), coord("y2", "0%", vh)
		local ax, ay = norm(apply(m, x1, y1))
		local bx, by = norm(apply(m, x2, y2))
		local dx, dy = bx - ax, by - ay
		local len = math.sqrt(dx * dx + dy * dy)
		if len < 1e-9 then
			return { type = "color", color = stops[#stops].color, opacity = if opacity < 1 then round(opacity, 4) else nil }
		end
		paint.gradientType = "linear"
		paint.center = { x = round((ax + bx) / 2, 4), y = round((ay + by) / 2, 4) }
		paint.size = { width = 1, height = round(len, 4) }
		-- direction (−sin r, −cos r): r = 0 runs upward, turning counter-clockwise
		paint.rotation = round(math.deg(math.atan2(-dx / len, -dy / len)), 3)
	else
		local cx, cy = coord("cx", "50%", vw), coord("cy", "50%", vh)
		local diag = math.sqrt((vw * vw + vh * vh) / 2)
		local r = coord("r", "50%", diag)
		if self:grad_attr(g, "fx") ~= nil or self:grad_attr(g, "fy") ~= nil then
			self.W.add("radial gradient focal points (fx, fy) were dropped")
		end
		local ccx, ccy = apply(m, cx, cy)
		local nx, ny = norm(ccx, ccy)
		-- the circle's axes on the Canvas, measured along the layer's axes
		local ex, ey = m[1] * r, m[2] * r
		local fx, fy = m[3] * r, m[4] * r
		local hw = math.sqrt(((ex * frame.ux + ey * frame.uy)) ^ 2 + ((fx * frame.ux + fy * frame.uy)) ^ 2) / frame.w
		local hh = math.sqrt(((ex * frame.vx + ey * frame.vy)) ^ 2 + ((fx * frame.vx + fy * frame.vy)) ^ 2) / frame.h
		paint.gradientType = "radial"
		paint.center = { x = round(nx, 4), y = round(ny, 4) }
		paint.size = { width = round(2 * hw, 4), height = round(2 * hh, 4) }
	end
	local spread = self:grad_attr(g, "spreadMethod")
	if spread == "reflect" or spread == "repeat" then
		self.W.add("gradient spreadMethod reflect/repeat drawn as pad")
	end
	if opacity < 1 then
		paint.opacity = round(opacity, 4)
	end
	return paint
end

-- A paint from a fill/stroke value, or nil for none.
function Imp:paint(value: any, st: any, opacity: number, ctx: any): any?
	if value == nil then
		return nil
	end
	local v = string.gsub(value, "^%s*(.-)%s*$", "%1")
	local url, rest = string.match(v, "^url%(%s*['\"]?(.-)['\"]?%s*%)%s*(.*)$")
	if url then
		local target = nil
		if string.sub(url, 1, 1) == "#" then
			target = self.ids[string.sub(url, 2)]
		else
			self.W.add("references outside the document (URLs, files) were ignored")
		end
		if target and (target.tag == "linearGradient" or target.tag == "radialGradient") then
			local g = self:gradient(target, ctx.ctm, ctx.lb, ctx.frame, opacity)
			if g then
				return g
			end
		elseif target and target.tag == "pattern" then
			self.W.add("pattern fills were replaced by their fallback colour (or none)")
		elseif target then
			self.W.add(`a fill referring to <{target.tag}> was dropped`)
		elseif string.sub(url, 1, 1) == "#" then
			self.W.add("a fill referring to a missing #id was dropped")
		end
		if rest == "" then
			return nil
		end
		v = rest
	end
	local c = parse_color(v)
	if c == "current" then
		c = parse_color(st.color or "black")
		if c == "current" then
			c = { 0, 0, 0, 1 }
		end
	end
	if c == "none" or c == nil then
		if c == nil then
			self.W.add(`a colour it couldn't read was dropped`)
		end
		return nil
	end
	local hex = hex_of(c, opacity)
	return hex
end

function Imp:num_prop(st: any, key: string, default: number): number
	local v = st[key]
	if v == nil then
		return default
	end
	local n = tonumber(v)
	if n == nil then
		local s = tostring(v)
		local x = scan_number((string.gsub(s, "^%s+", "")), 1)
		if x and string.find(s, "%%") then
			n = x / 100
		else
			n = x
		end
	end
	return if n then clamp(n, 0, 1) else default
end

-- fill, stroke and fillRule of a shape layer onto `node`.
-- `open`: "line" (never filled), "polyline" or nil.
function Imp:style_shape(node: any, st: any, ctx: any, open: string?)
	local fo = self:num_prop(st, "fill-opacity", 1)
	local so = self:num_prop(st, "stroke-opacity", 1)
	if not open or open == "polyline" then
		local f = self:paint(st.fill, st, fo, ctx)
		if f then
			node.fill = f
		end
	end
	local sp = self:paint(st.stroke, st, so, ctx)
	if sp then
		local w = length(st["stroke-width"] or "1", self.diag, st["font-size"]) or 1
		local scale = if st["vector-effect"] == "non-scaling-stroke" then 1 else ctx.sw
		w *= scale
		if w > 0 and finite(w) then
			local stroke: any = { fill = sp, thickness = round(w, 3), align = "center" }
			local cap = st["stroke-linecap"]
			if cap == "round" or cap == "square" then
				stroke.cap = cap
			end
			local join = st["stroke-linejoin"]
			if join == "round" or join == "bevel" then
				stroke.join = join
			elseif join == "arcs" or join == "miter-clip" then
				stroke.join = "miter"
			end
			local dash = st["stroke-dasharray"]
			if type(dash) == "string" and dash ~= "none" then
				local list = {}
				local sum = 0
				for part in string.gmatch(dash, "[^%s,]+") do
					local d = length(part, self.diag, st["font-size"])
					if not d or d < 0 then
						list = {}
						break
					end
					table.insert(list, round(d * scale, 3))
					sum += d
				end
				if #list % 2 == 1 then
					local n = #list
					for k = 1, n do
						table.insert(list, list[k])
					end
				end
				if #list > 0 and sum > 0 then
					stroke.dashPattern = list
					if st["stroke-dashoffset"] ~= nil and tonumber(st["stroke-dashoffset"]) ~= 0 then
						self.W.add("stroke-dashoffset was dropped")
					end
				end
			end
			node.stroke = stroke
		end
	end
	if st["fill-rule"] == "evenodd" and node.type == "path" then
		node.fillRule = "evenodd"
	end
end

-- Features read but not kept, once each.
function Imp:note_unsupported(el: any, st: any)
	if st["clip-path"] and st["clip-path"] ~= "none" then
		self.W.add("clip paths were dropped: clipped content shows whole")
	end
	if st.mask and st.mask ~= "none" then
		self.W.add("masks were dropped")
	end
	if st.filter and st.filter ~= "none" then
		self.W.add("filters (blur, shadow, …) were dropped")
	end
	if (st["marker-start"] or st["marker-mid"] or st["marker-end"] or st.marker) then
		self.W.add("markers (arrowheads) were dropped")
	end
end

-- ── layers ──

-- A leaf: its node, and its corners on the Canvas for the parent's bounds.
local function leaf(node: any, corners: { number }): any
	return { node = node, corners = corners }
end

local function corners_bounds(c: { number }): (number, number, number, number)
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	for k = 1, #c, 2 do
		x0 = math.min(x0, c[k])
		x1 = math.max(x1, c[k])
		y0 = math.min(y0, c[k + 1])
		y1 = math.max(y1, c[k + 1])
	end
	return x0, y0, x1, y1
end

-- An axis-aligned or turned box for a local rectangle under `m`, when `m`
-- has no skew: { x, y, w, h, rot, ux, uy, vx, vy }; nil otherwise.
local function boxed(m: { number }, x: number, y: number, w: number, h: number): any?
	local p0x, p0y = apply(m, x, y)
	local p1x, p1y = apply(m, x + w, y)
	local p3x, p3y = apply(m, x, y + h)
	local ux, uy = p1x - p0x, p1y - p0y
	local vx, vy = p3x - p0x, p3y - p0y
	local lu, lv = math.sqrt(ux * ux + uy * uy), math.sqrt(vx * vx + vy * vy)
	if lu < 1e-9 or lv < 1e-9 then
		return nil
	end
	if math.abs(ux * vx + uy * vy) / (lu * lv) > 1e-6 then
		return nil -- skewed
	end
	if ux * vy - uy * vx < 0 then
		-- mirrored: the same rectangle from the next corner along one edge,
		-- that edge reversed, so the width then the height edge turn
		-- clockwise; of the two, the one turned least
		local a = math.abs(math.atan2(-uy, -ux))
		local b = math.abs(math.atan2(uy, ux))
		if a <= b then
			p0x, p0y = p0x + ux, p0y + uy
			ux, uy = -ux, -uy
		else
			p0x, p0y = p0x + vx, p0y + vy
			vx, vy = -vx, -vy
		end
	end
	local rot = math.deg(math.atan2(uy, ux))
	local rr = round(rot, 3)
	if math.abs(rr) < 1e-3 then
		rr = 0
	end
	-- an axis-aligned box keeps its top-left corner as x, y
	if rr == 0 then
		local x0, y0 = math.min(p0x, p0x + ux + vx), math.min(p0y, p0y + uy + vy)
		return { x = x0, y = y0, w = lu, h = lv, rot = 0, ux = 1, uy = 0, vx = 0, vy = 1 }
	end
	return { x = p0x, y = p0y, w = lu, h = lv, rot = -rr, ux = ux / lu, uy = uy / lu, vx = vx / lv, vy = vy / lv }
end

local function box_corners(b: any): { number }
	local ax, ay = b.ux * b.w, b.uy * b.w
	local bx, by = b.vx * b.h, b.vy * b.h
	return { b.x, b.y, b.x + ax, b.y + ay, b.x + ax + bx, b.y + ay + by, b.x + bx, b.y + by }
end

function Imp:path_layer(el: any, st: any, ctm: { number }, segs: { any }, kind: any): any?
	if #segs == 0 or not drawable(segs) then
		return nil
	end
	local lx0, ly0, lx1, ly1 = seg_bounds(segs)
	local world = transform_segments(segs, ctm)
	if not segs_finite(world) then
		self.W.add("a shape with coordinates out of range was dropped")
		return nil
	end
	local x0, y0, x1, y1 = seg_bounds(world)
	local w, h = x1 - x0, y1 - y0
	-- a flat path (a straight line) gets a 1 px box so it can be stretched
	if w < 1e-6 then
		x0 -= 0.5
		w = 1
	end
	if h < 1e-6 then
		y0 -= 0.5
		h = 1
	end
	self:budget_node()
	local node: any = {
		id = self:new_id(),
		type = "path",
		name = self:name_of(el),
		x = x0, y = y0,
		width = round(w, 3), height = round(h, 3),
		viewBox = { round(x0, 3), round(y0, 3), round(w, 3), round(h, 3) },
		geometry = geometry(world),
	}
	local ctx = {
		ctm = ctm,
		lb = { x = lx0, y = ly0, w = lx1 - lx0, h = ly1 - ly0 },
		frame = { ox = x0, oy = y0, ux = 1, uy = 0, vx = 0, vy = 1, w = w, h = h },
		sw = scale_of(ctm),
	}
	self:style_shape(node, st, ctx, kind)
	if node.fill == nil and node.stroke == nil then
		self.W.add("shapes with neither fill nor stroke were left out")
		self.made -= 1
		return nil
	end
	return leaf(node, { x0, y0, x0 + w, y0, x0 + w, y0 + h, x0, y0 + h })
end

-- A rect or ellipse as a native layer when the transform keeps it one.
function Imp:box_layer(el: any, st: any, ctm: { number }, t: string, x: number, y: number, w: number, h: number, r: number?): any?
	local b = boxed(ctm, x, y, w, h)
	if not b then
		return nil
	end
	self:budget_node()
	local node: any = { id = self:new_id(), type = t, name = self:name_of(el), x = b.x, y = b.y, width = round(b.w, 3), height = round(b.h, 3) }
	if b.rot ~= 0 then
		node.rotation = b.rot
	end
	if r and r > 0 then
		node.cornerRadius = round(r * scale_of(ctm), 3)
	end
	local ctx = { ctm = ctm, lb = { x = x, y = y, w = w, h = h }, frame = { ox = b.x, oy = b.y, ux = b.ux, uy = b.uy, vx = b.vx, vy = b.vy, w = b.w, h = b.h }, sw = scale_of(ctm) }
	self:style_shape(node, st, ctx, nil)
	if node.fill == nil and node.stroke == nil then
		self.W.add("shapes with neither fill nor stroke were left out")
		self.made -= 1
		return nil
	end
	return leaf(node, box_corners(b))
end

function Imp:shape(el: any, st: any, ctm: { number }): any?
	local a = el.attrs
	local t = el.tag
	local em = st["font-size"]
	local function L(key: string, ref: number, default: number?): number?
		local v = length(a[key], ref, em)
		if v == nil then
			return default
		end
		return v
	end
	local vw, vh, diag = self.vw, self.vh, self.diag
	if t == "rect" then
		local x, y = L("x", vw, 0) :: number, L("y", vh, 0) :: number
		local w, h = L("width", vw, 0) :: number, L("height", vh, 0) :: number
		if w <= 0 or h <= 0 then
			return nil
		end
		local rx, ry = L("rx", vw), L("ry", vh)
		if a.rx == "auto" then
			rx = nil
		end
		if a.ry == "auto" then
			ry = nil
		end
		rx = rx or ry or 0
		ry = ry or rx or 0
		rx = clamp(rx :: number, 0, w / 2)
		ry = clamp(ry :: number, 0, h / 2)
		local m = ctm
		-- native when corners are round (circular after scaling) or square
		local sx = math.sqrt(m[1] * m[1] + m[2] * m[2])
		local sy = math.sqrt(m[3] * m[3] + m[4] * m[4])
		if rx == 0 or ry == 0 or math.abs(rx * sx - ry * sy) < 1e-3 then
			local got = self:box_layer(el, st, ctm, "rectangle", x, y, w, h, if rx > 0 and ry > 0 then rx * sx / scale_of(ctm) else nil)
			if got then
				return got
			end
		end
		return self:path_layer(el, st, ctm, rect_segs(x, y, w, h, rx, ry), nil)
	elseif t == "circle" or t == "ellipse" then
		local cx, cy = L("cx", vw, 0) :: number, L("cy", vh, 0) :: number
		local rx, ry
		if t == "circle" then
			local r = L("r", diag, 0) :: number
			rx, ry = r, r
		else
			rx, ry = L("rx", vw), L("ry", vh)
			if a.rx == "auto" then
				rx = nil
			end
			if a.ry == "auto" then
				ry = nil
			end
			rx = rx or ry or 0
			ry = ry or rx or 0
		end
		if (rx :: number) <= 0 or (ry :: number) <= 0 then
			return nil
		end
		local got = self:box_layer(el, st, ctm, "ellipse", cx - rx, cy - ry, 2 * rx, 2 * ry, nil)
		if got then
			return got
		end
		return self:path_layer(el, st, ctm, ellipse_segs(cx, cy, rx :: number, ry :: number), nil)
	elseif t == "line" then
		local x1, y1, x2, y2 = L("x1", vw, 0) :: number, L("y1", vh, 0) :: number, L("x2", vw, 0) :: number, L("y2", vh, 0) :: number
		return self:path_layer(el, st, ctm, { { "M", x1, y1 }, { "L", x2, y2 } }, "line")
	elseif t == "polyline" or t == "polygon" then
		local v = numbers(a.points, LIMITS.pathNumbers)
		self.budget.n += #v
		if self.budget.n > LIMITS.totalNumbers then
			self.W.add("path data past the size limit was cut")
			return nil
		end
		if #v < 4 then
			return nil
		end
		local segs = { { "M", v[1], v[2] } }
		for k = 3, #v - 1, 2 do
			table.insert(segs, { "L", v[k], v[k + 1] })
		end
		if t == "polygon" then
			table.insert(segs, { "Z" })
		end
		return self:path_layer(el, st, ctm, segs, if t == "polyline" then "polyline" else nil)
	elseif t == "path" then
		local d = a.d
		if type(d) ~= "string" then
			return nil
		end
		return self:path_layer(el, st, ctm, parse_path(d, self.W, self.budget), nil)
	end
	return nil
end

-- ── text ──

local GENERIC_FONTS = { ["sans-serif"] = false, ["system-ui"] = false, ["ui-sans-serif"] = false, serif = "Instrument Serif", ["ui-serif"] = "Instrument Serif", monospace = "Geist Mono", ["ui-monospace"] = "Geist Mono", cursive = false, fantasy = false }

local function font_family(s: any): string?
	if type(s) ~= "string" then
		return nil
	end
	local generic = nil
	for part in string.gmatch(s, "[^,]+") do
		local f = string.gsub(part, "^%s*['\"]?(.-)['\"]?%s*$", "%1")
		local g = GENERIC_FONTS[string.lower(f)]
		if g == nil and f ~= "" then
			return f
		elseif g and not generic then
			generic = g
		end
	end
	return generic or nil
end

local function font_weight(s: any): number?
	if s == nil then
		return nil
	end
	local v = string.lower(tostring(s))
	if v == "bold" or v == "bolder" then
		return 700
	elseif v == "normal" then
		return 400
	elseif v == "lighter" then
		return 300
	end
	local n = tonumber(v)
	return if n then clamp(math.floor(n / 100 + 0.5) * 100, 100, 900) else nil
end

local function collapse(s: string): string
	s = string.gsub(s, "[\t\r\n]", " ")
	s = string.gsub(s, "  +", " ")
	return s
end

-- Text runs: each starts at a baseline point and goes on until a tspan with
-- its own x or y. { x, y, content, st }.
function Imp:text_runs(el: any, st: any): { any }
	local runs = {}
	local em = st["font-size"]
	local function first(s: any, ref: number): number?
		local v = numbers(s, 1)[1]
		if v == nil then
			return nil
		end
		-- a unit or percentage on the first item
		local raw = string.match(tostring(s), "^%s*([^%s,]+)")
		return length(raw, ref, em) or v
	end
	local cx = first(el.attrs.x, self.vw) or 0
	local cy = first(el.attrs.y, self.vh) or 0
	cx += first(el.attrs.dx, self.vw) or 0
	cy += first(el.attrs.dy, self.vh) or 0
	local cur = { x = cx, y = cy, parts = {}, st = st }
	table.insert(runs, cur)
	local function walk(e, est)
		for _, c in e.children do
			if type(c) == "string" then
				table.insert(cur.parts, c)
			elseif type(c) == "table" and (c.tag == "tspan" or c.tag == "a") then
				local cst = computed(c, est, self.rules)
				if cst.display == "none" then
					continue
				end
				local a = c.attrs
				local cem = cst["font-size"]
				local nx = numbers(a.x, 1)[1]
				local ny = numbers(a.y, 1)[1]
				local ddx = if a.dx then length(string.match(a.dx, "^%s*([^%s,]+)"), self.vw, cem) else nil
				local ddy = if a.dy then length(string.match(a.dy, "^%s*([^%s,]+)"), self.vh, cem) else nil
				if nx or ny or (ddy and ddy ~= 0) then
					cx = (nx or cx) + (ddx or 0)
					cy = (ny or cy) + (ddy or 0)
					cur = { x = cx, y = cy, parts = {}, st = cst }
					table.insert(runs, cur)
				end
				walk(c, cst)
			elseif type(c) == "table" and c.tag == "textPath" then
				self.W.add("text on a path was placed as plain text")
				walk(c, est)
			end
		end
	end
	walk(el, st)
	local out = {}
	for _, r in runs do
		local s = collapse(table.concat(r.parts))
		s = string.gsub(s, "^ +", "")
		s = string.gsub(s, " +$", "")
		if s ~= "" then
			table.insert(out, { x = r.x, y = r.y, content = s, st = r.st })
		end
	end
	return out
end

function Imp:text_layers(el: any, st: any, ctm: { number }): { any }
	local out = {}
	for _, run in self:text_runs(el, st) do
		local rst = run.st
		if rst.display == "none" or rst.visibility == "hidden" or rst.visibility == "collapse" then
			continue
		end
		local scale = scale_of(ctm)
		local size = (rst["font-size"] or 16)
		local ls = length(rst["letter-spacing"], nil, size)
		local count = utf8.len(run.content) or #run.content
		local est = count * size * CHAR_W + count * (ls or 0)
		local anchor = rst["text-anchor"]
		local left, boxw = run.x, nil
		if anchor == "middle" or anchor == "end" then
			boxw = est * 1.5 + size
			left = if anchor == "middle" then run.x - boxw / 2 else run.x - boxw
		end
		local top = run.y - size * BASELINE
		local lh = size * 1.3
		local det_ = det(ctm)
		if math.abs(det_) < 1e-12 then
			continue
		end
		local b = boxed(ctm, left, top, boxw or math.max(est, 1), lh)
		local tx, ty = apply(ctm, left, top)
		local rot = 0
		if b then
			rot = b.rot
		else
			self.W.add("skewed text was placed unskewed")
			rot = -round(math.deg(math.atan2(ctm[2], ctm[1])), 3)
		end
		if det_ < 0 then
			self.W.add("mirrored text was placed unmirrored")
			rot = -round(math.deg(math.atan2(ctm[2], ctm[1])), 3)
		end
		self:budget_node()
		local node: any = {
			id = self:new_id(),
			type = "text",
			name = clean_name(el.attrs.id) or clean_name(string.sub(run.content, 1, 40)) or "Text",
			x = tx, y = ty,
			content = run.content,
			fontSize = round(size * scale, 3),
		}
		if rot ~= 0 then
			node.rotation = rot
		end
		local fam = font_family(rst["font-family"])
		if fam then
			node.fontFamily = fam
		end
		local fw = font_weight(rst["font-weight"])
		if fw and fw ~= 400 then
			node.fontWeight = fw
		end
		if ls and ls ~= 0 then
			node.letterSpacing = round(ls * scale, 3)
		end
		if rst["font-style"] == "italic" or rst["font-style"] == "oblique" then
			self.W.add("italic text was set upright")
		end
		local deco: any = rst["text-decoration"]
		if type(deco) == "string" then
			if string.find(deco, "underline", 1, true) then
				node.underline = true
			end
			if string.find(deco, "line-through", 1, true) then
				node.strikethrough = true
			end
		end
		if boxw then
			node.width = round(boxw * scale, 3)
			node.textGrowth = "fixed_width"
			node.textAlign = if anchor == "middle" then "center" else "right"
		end
		local wpx = (boxw or math.max(est, 1)) * scale
		local hpx = lh * scale
		local frame
		if b then
			frame = { ox = b.x, oy = b.y, ux = b.ux, uy = b.uy, vx = b.vx, vy = b.vy, w = b.w, h = b.h }
		else
			local r = math.rad(-rot)
			frame = { ox = tx, oy = ty, ux = math.cos(r), uy = math.sin(r), vx = -math.sin(r), vy = math.cos(r), w = wpx, h = hpx }
		end
		local ctx = { ctm = ctm, lb = { x = left, y = top, w = boxw or math.max(est, 1), h = lh }, frame = frame, sw = scale }
		local fo = self:num_prop(rst, "fill-opacity", 1)
		local f = self:paint(rst.fill, rst, fo, ctx)
		if f == nil then
			if rst.stroke and rst.stroke ~= "none" then
				-- outlined text: draw it in its stroke colour
				f = self:paint(rst.stroke, rst, self:num_prop(rst, "stroke-opacity", 1), ctx)
				self.W.add("text strokes were drawn as fills")
			end
			if f == nil then
				self.made -= 1
				continue
			end
		elseif rst.stroke and rst.stroke ~= "none" then
			self.W.add("text strokes were dropped")
		end
		node.fill = f
		local op = self:num_prop(rst, "opacity", 1)
		if op < 1 and run.st ~= st then
			node.opacity = round(op, 4)
		end
		local c = box_corners({ x = frame.ox, y = frame.oy, ux = frame.ux, uy = frame.uy, vx = frame.vx, vy = frame.vy, w = frame.w, h = frame.h })
		table.insert(out, leaf(node, c))
	end
	return out
end

-- ── the tree ──

local SKIP = {
	defs = true, title = true, desc = true, metadata = true, style = true, linearGradient = true, radialGradient = true,
	stop = true, clipPath = true, mask = true, marker = true, pattern = true, filter = true, symbol = true,
	script = "scripts were ignored", image = "raster images were left out", foreignObject = "foreignObject (HTML) content was left out",
	video = "media elements were left out", audio = "media elements were left out", iframe = "embedded documents were left out",
	animate = "animations were ignored", animateTransform = "animations were ignored", animateMotion = "animations were ignored",
	set = "animations were ignored", mpath = true, cursor = true, view = true, font = "SVG fonts were ignored",
	["font-face"] = "SVG fonts were ignored", glyph = true, ["missing-glyph"] = true, solidcolor = true, meshgradient = "mesh gradients were left out",
	hatch = "hatch fills were left out", feBlend = true, discard = true,
}
local SHAPES = { rect = true, circle = true, ellipse = true, line = true, polyline = true, polygon = true, path = true }

-- Children of a container element as layers.
function Imp:children(el: any, st: any, ctm: { number }, depth: number, out: { any })
	for _, c in el.children do
		if type(c) == "table" then
			self:element(c, st, ctm, depth, out)
		end
	end
end

-- A group's layer from its children's: its box is their bounds.
function Imp:group(el: any, st: any, kids: { any }, out: { any }, depth: number, name: string?)
	if #kids == 0 then
		return
	end
	local op = self:num_prop(st, "opacity", 1)
	-- too deep for Vu: its children join the parent
	if depth >= LIMITS.groups then
		self.W.add(`groups nested past {LIMITS.groups} levels were flattened`)
		if op < 1 then
			for _, k in kids do
				k.node.opacity = round((k.node.opacity or 1) * op, 4)
			end
		end
		for _, k in kids do
			table.insert(out, k)
		end
		return
	end
	self:budget_node()
	local corners = {}
	for _, k in kids do
		local x0, y0, x1, y1 = corners_bounds(k.corners)
		table.insert(corners, x0)
		table.insert(corners, y0)
		table.insert(corners, x1)
		table.insert(corners, y1)
	end
	local node: any = { id = self:new_id(), type = "frame", name = name or self:name_of(el) }
	if op < 1 then
		node.opacity = round(op, 4)
	end
	table.insert(out, { node = node, corners = corners, kids = kids })
end

function Imp:element(el: any, parent_st: any, ctm: { number }, depth: number, out: { any })
	local t = el.tag
	if el.prefix and el.prefix ~= "svg" then
		return -- editor metadata (sodipodi:, inkscape:, …)
	end
	local skip = SKIP[t]
	if skip then
		if type(skip) == "string" then
			self.W.add(skip)
		end
		return
	end
	for k in el.attrs do
		if string.match(string.lower(k), "^on%a") then
			self.W.add("event handler attributes were ignored")
			break
		end
	end
	local st = computed(el, parent_st, self.rules)
	if st.display == "none" then
		return
	end
	self:note_unsupported(el, st)
	local m = ctm
	if el.attrs.transform then
		m = mul(ctm, parse_transform(el.attrs.transform, self.W.add))
	end
	if math.abs(det(m)) < 1e-12 then
		return -- squashed flat: nothing shows
	end
	if SHAPES[t] then
		if st.visibility == "hidden" or st.visibility == "collapse" then
			return
		end
		local got = self:shape(el, st, m)
		if got then
			local op = self:num_prop(st, "opacity", 1)
			if op < 1 then
				got.node.opacity = round(op, 4)
			end
			table.insert(out, got)
		end
	elseif t == "text" then
		local got = self:text_layers(el, st, m)
		local op = self:num_prop(st, "opacity", 1)
		if #got == 1 then
			if op < 1 then
				got[1].node.opacity = round(op * (got[1].node.opacity or 1), 4)
			end
			table.insert(out, got[1])
		elseif #got > 1 then
			self:group(el, st, got, out, depth, nil)
		end
	elseif t == "g" or t == "a" then
		local kids = {}
		self:children(el, st, m, depth + 1, kids)
		self:group(el, st, kids, out, depth, nil)
	elseif t == "switch" then
		local kids = {}
		for _, c in el.children do
			if type(c) == "table" and not SKIP[c.tag] and not (c.prefix and c.prefix ~= "svg") then
				self:element(c, st, m, depth + 1, kids)
				if #kids > 0 then
					break
				end
			end
		end
		self:group(el, st, kids, out, depth, nil)
	elseif t == "svg" then
		-- a nested viewport
		local a = el.attrs
		local x, y = length(a.x, self.vw, 16) or 0, length(a.y, self.vh, 16) or 0
		local w = length(a.width, self.vw, 16) or self.vw
		local h = length(a.height, self.vh, 16) or self.vh
		local vm = M.viewbox_matrix(a.viewBox, a.preserveAspectRatio, w, h)
		local kids = {}
		self:children(el, st, mul(mul(m, translate(x, y)), vm), depth + 1, kids)
		if #kids > 0 then
			self.W.add("nested <svg> viewports don't clip their content")
		end
		self:group(el, st, kids, out, depth, nil)
	elseif t == "use" then
		local target = self:href(el)
		if not target then
			if el.attrs.href or el.attrs["xlink:href"] then
				self.W.add("a <use> of a missing #id was left out")
			end
			return
		end
		if self.use_stack[target] then
			self.W.add("a <use> that refers to itself was left out")
			return
		end
		if self.use_depth >= LIMITS.useDepth then
			self.W.add(`<use> nested past {LIMITS.useDepth} levels was left out`)
			return
		end
		self.uses += 1
		if self.uses > LIMITS.useCount then
			fail(`more than {LIMITS.useCount} <use> copies`)
		end
		local a = el.attrs
		local ux, uy = length(a.x, self.vw, 16) or 0, length(a.y, self.vh, 16) or 0
		local um = mul(m, translate(ux, uy))
		self.use_stack[target] = true
		self.use_depth += 1
		local kids = {}
		if target.tag == "symbol" then
			local w = length(a.width, self.vw, 16) or length(target.attrs.width, self.vw, 16) or self.vw
			local h = length(a.height, self.vh, 16) or length(target.attrs.height, self.vh, 16) or self.vh
			local vm = M.viewbox_matrix(target.attrs.viewBox, target.attrs.preserveAspectRatio, w, h)
			local sst = computed(target, st, self.rules)
			if sst.display ~= "none" then
				local sm = mul(um, vm)
				if target.attrs.transform then
					sm = mul(sm, parse_transform(target.attrs.transform, self.W.add))
				end
				self:children(target, sst, sm, depth + 1, kids)
			end
		elseif SKIP[target.tag] then
			-- a <use> of a gradient, defs, … draws nothing
		else
			self:element(target, st, um, depth + 1, kids)
		end
		self.use_depth -= 1
		self.use_stack[target] = nil
		-- one copied layer keeps its own node; several are grouped
		local op = self:num_prop(st, "opacity", 1)
		if #kids == 1 and op >= 1 then
			table.insert(out, kids[1])
		else
			self:group(el, st, kids, out, depth, nil)
		end
	else
		if not self.unknown[t] then
			self.unknown[t] = true
			self.W.add(`<{t}> isn't an SVG element it knows; it was left out`)
		end
	end
end

-- Children's x, y relative to their parent's box, and a group's x, y from
-- its children's bounds. Returns the layer's bounds on the Canvas.
local function place(entry: any, ox: number, oy: number)
	local node = entry.node
	if entry.kids then
		local x0, y0 = corners_bounds(entry.corners)
		node.x, node.y = round(x0 - ox, 3), round(y0 - oy, 3)
		node.children = {}
		for _, k in entry.kids do
			place(k, x0, y0)
			table.insert(node.children, k.node)
		end
	else
		node.x, node.y = round(node.x - ox, 3), round(node.y - oy, 3)
	end
end

-- viewBox → viewport, with preserveAspectRatio.
function M.viewbox_matrix(viewBox: any, par: any, w: number, h: number): { number }
	local vb = numbers(viewBox, 4)
	if #vb ~= 4 or vb[3] <= 0 or vb[4] <= 0 then
		return ID
	end
	local sx, sy = w / vb[3], h / vb[4]
	local align, mode = "xmidymid", "meet"
	if type(par) == "string" then
		local a, m = string.match(string.lower(par), "^%s*(%S+)%s*(%S*)")
		if a == "defer" then
			a, m = string.match(string.lower(par), "^%s*defer%s+(%S+)%s*(%S*)")
		end
		align = a or align
		if m == "slice" then
			mode = "slice"
		end
	end
	if align == "none" then
		return mul({ sx, 0, 0, sy, 0, 0 }, translate(-vb[1], -vb[2]))
	end
	local s = if mode == "slice" then math.max(sx, sy) else math.min(sx, sy)
	local tx, ty = -vb[1] * s, -vb[2] * s
	local fw, fh = w - vb[3] * s, h - vb[4] * s
	if string.find(align, "xmid", 1, true) then
		tx += fw / 2
	elseif string.find(align, "xmax", 1, true) then
		tx += fw
	end
	if string.find(align, "ymid", 1, true) then
		ty += fh / 2
	elseif string.find(align, "ymax", 1, true) then
		ty += fh
	end
	return { s, 0, 0, s, tx, ty }
end

local function taken_fn(t: any): (string) -> boolean
	if type(t) == "function" then
		return function(id)
			return t(id) == true
		end
	elseif type(t) == "table" then
		return function(id)
			return t[id] ~= nil
		end
	end
	return function(_)
		return false
	end
end

local function run(text: any, opts: any, W: any): any
	if type(text) ~= "string" then
		fail("fromSvg takes the SVG as text")
	end
	if #text > LIMITS.bytes then
		fail(`the SVG is larger than {LIMITS.bytes // (1024 * 1024)} MB`)
	end
	if string.sub(text, 1, 3) == "\239\187\191" then
		text = string.sub(text, 4)
	end
	if string.find(text, "\0", 1, true) then
		fail("not SVG text (it has NUL bytes)")
	end
	if not utf8.len(text) then
		fail("not SVG text (it isn't UTF-8)")
	end
	local root = parse_xml(text, W)
	if not root or root.tag ~= "svg" or (root.prefix and root.prefix ~= "svg") then
		fail("not an SVG document (its root element isn't <svg>)")
	end
	local self = setmetatable({
		W = W,
		ids = {},
		rules = {},
		budget = { n = 0 },
		made = 0,
		next_id = 0,
		prefix = if type(opts.idPrefix) == "string" and opts.idPrefix ~= "" and not string.find(opts.idPrefix, "/", 1, true) then opts.idPrefix else "svg",
		taken = taken_fn(opts.taken),
		use_stack = {},
		use_depth = 0,
		uses = 0,
		unknown = {},
	}, Imp)
	self:index(root)
	-- every <style>, wherever it is
	local function styles(e)
		for _, c in e.children do
			if type(c) == "table" then
				if c.tag == "style" and (c.attrs.type == nil or string.find(string.lower(c.attrs.type), "css", 1, true)) then
					parse_css(self:text_of(c), self.rules, W)
				elseif c.tag ~= "script" and c.tag ~= "foreignObject" then
					styles(c)
				end
			end
		end
	end
	styles(root)
	-- the viewport
	local a = root.attrs
	local vb = numbers(a.viewBox, 4)
	local has_vb = #vb == 4 and vb[3] > 0 and vb[4] > 0
	if a.viewBox and not has_vb then
		W.add("a viewBox it couldn't read was ignored")
	end
	local w = length(a.width, nil, 16)
	local h = length(a.height, nil, 16)
	if w and w <= 0 then
		w = nil
	end
	if h and h <= 0 then
		h = nil
	end
	if has_vb then
		if w and not h then
			h = w * vb[4] / vb[3]
		elseif h and not w then
			w = h * vb[3] / vb[4]
		end
		w, h = w or vb[3], h or vb[4]
	end
	w, h = w or 300, h or 150
	if w > LIMITS.size or h > LIMITS.size then
		local k = LIMITS.size / math.max(w, h)
		w, h = w * k, h * k
		W.add(`the SVG was scaled down to fit {LIMITS.size} px`)
	end
	-- percentages inside resolve against the viewBox (user units)
	self.vw = if has_vb then vb[3] else w
	self.vh = if has_vb then vb[4] else h
	self.diag = math.sqrt((self.vw * self.vw + self.vh * self.vh) / 2)
	local ctm = M.viewbox_matrix(a.viewBox, a.preserveAspectRatio, w, h)
	local st = computed(root, ROOT_STYLE, self.rules)
	if root.attrs.transform then
		ctm = mul(ctm, parse_transform(root.attrs.transform, W.add))
	end
	local kids = {}
	self:note_unsupported(root, st)
	self:children(root, st, ctm, 1, kids)
	local frame: any = {
		id = self:new_id(),
		type = "frame",
		name = clean_name(opts.name) or (function()
			for _, c in root.children do
				if type(c) == "table" and c.tag == "title" then
					return clean_name(self:text_of(c))
				end
			end
			return nil
		end)() or "SVG",
		x = if type(opts.x) == "number" and finite(opts.x) then opts.x else 0,
		y = if type(opts.y) == "number" and finite(opts.y) then opts.y else 0,
		width = round(w, 3),
		height = round(h, 3),
		clip = true,
	}
	local op = self:num_prop(st, "opacity", 1)
	if op < 1 then
		frame.opacity = round(op, 4)
	end
	if #kids > 0 then
		frame.children = {}
		for _, k in kids do
			place(k, 0, 0)
			table.insert(frame.children, k.node)
		end
	else
		W.add("the SVG has nothing Vu can draw")
	end
	return { version = "1.0", children = { frame } }
end

-- SVG text → (Vu design doc, warnings) or (nil, { error, … }).
function M.fromSvg(text: string, opts: any?): (any?, { string })
	local W = warner()
	local ok, res = pcall(run, text, if type(opts) == "table" then opts else {}, W)
	if ok then
		return res, W.list()
	end
	local msg
	if type(res) == "table" and getmetatable(res) == Fail then
		msg = res.msg
	else
		msg = "the SVG couldn't be read: " .. tostring(res)
	end
	return nil, W.list(msg)
end

-- for tests
M._parse_path = function(d: string): { any }
	local W = warner()
	return parse_path(d, W, { n = 0 }), W.list()
end
M._parse_color = parse_color
M._parse_transform = function(s: string): { number }
	return parse_transform(s, function() end)
end

return M
