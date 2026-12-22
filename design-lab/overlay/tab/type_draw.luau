--!nonstrict
-- Lane 09 Typography: text the canvas's own `c:text` can't set, drawn line
-- by line (audit 064, 065):
--   - justified paragraphs: each wrapped line but the last of a paragraph
--     spread to the box's width, word by word;
--   - underline and strikethrough: a rule under or through each line's ink
--     width, in the text's colour, scaled with the canvas;
--   - a variable font's slant (`slnt` axis, `t.slant` degrees, negative
--     leans right): each line sheared about its own baseline, as the
--     canvas text has no variation axes (exports set the axis itself).
-- draw.luau calls `M.text` for such texts and falls back to its own single
-- `c:text` when this returns false. Line breaks follow the words' measured
-- widths (`c:measure_text`), greedy as the shaper wraps; a word longer than
-- the box breaks between characters.

local M = {}

local cache: { [string]: { any } } = {}
local cached = 0
M.LIMIT = 4000

-- The measuring options of a text item, without wrap or alignment.
local function measure_opts(t: any): any
	return {
		font = t.font,
		size = t.size or 14,
		weight = t.weight,
		italic = t.italic,
		line_height = t.lh,
		letter_spacing = if t.ls and t.ls ~= 0 then t.ls else nil,
	}
end

local function width_of(c: any, s: string, o: any): number
	if s == "" then
		return 0
	end
	local ok, w = pcall(c.measure_text, c, s, o)
	return if ok and type(w) == "number" then w else 0
end

local function chars(s: string): { string }
	local out = {}
	for _, cp in utf8.codes(s) do
		table.insert(out, utf8.char(cp))
	end
	if #out == 0 and s ~= "" then
		for i = 1, #s do
			table.insert(out, string.sub(s, i, i))
		end
	end
	return out
end

-- Lines of `t` at its wrap width: { { s, w, last, words = { { s, w } } } }.
function M.lines(c: any, t: any): { any }
	local o = measure_opts(t)
	local key = table.concat({ t.s or "", tostring(t.font), tostring(o.size), tostring(t.weight), tostring(t.italic), tostring(t.ls), tostring(t.wrap) }, "\1")
	local hit = cache[key]
	if hit then
		return hit
	end
	local space = width_of(c, "a a", o) - width_of(c, "aa", o)
	if space <= 0 then
		space = o.size * 0.25
	end
	local out = {}
	local text = if type(t.s) == "string" then t.s else tostring(t.s or "")
	for para in string.gmatch(text .. "\n", "(.-)\n") do
		local words = {}
		for w in string.gmatch(para, "%S+") do
			table.insert(words, { s = w, w = width_of(c, w, o) })
		end
		local wrap = t.wrap
		if not wrap or wrap <= 0 then
			table.insert(out, { s = para, w = width_of(c, para, o), last = true, words = words })
			continue
		end
		local line, lw = {}, 0
		local function flush(last: boolean)
			local parts = {}
			for _, w in line do
				table.insert(parts, w.s)
			end
			local s = table.concat(parts, " ")
			table.insert(out, { s = s, w = if #line > 0 then lw else 0, last = last, words = line })
			line, lw = {}, 0
		end
		if #words == 0 then
			table.insert(out, { s = "", w = 0, last = true, words = {} })
			continue
		end
		for _, w in words do
			if w.w > wrap then
				-- (a word wider than the box: broken between characters)
				if #line > 0 then
					flush(false)
				end
				local piece, pw = "", 0
				for _, ch in chars(w.s) do
					local cw = width_of(c, piece .. ch, o)
					if cw > wrap and piece ~= "" then
						table.insert(line, { s = piece, w = pw })
						lw = pw
						flush(false)
						piece = ch
						pw = width_of(c, ch, o)
					else
						piece, pw = piece .. ch, cw
					end
				end
				if piece ~= "" then
					table.insert(line, { s = piece, w = pw })
					lw = pw
				end
				continue
			end
			local add = if #line > 0 then space + w.w else w.w
			if #line > 0 and lw + add > wrap + 0.01 then
				flush(false)
				add = w.w
			end
			table.insert(line, w)
			lw += add
		end
		flush(true)
	end
	if cached > M.LIMIT then
		table.clear(cache)
		cached = 0
	end
	cache[key] = out
	cached += 1
	return out
end

-- Whether `t` needs this module.
function M.wanted(t: any): boolean
	return type(t) == "table" and (t.under == true or t.strike == true or (t.align == "justify" and t.wrap ~= nil) or (type(t.slant) == "number" and t.slant ~= 0))
end

local function map(m: any, x: number, y: number): (number, number)
	return m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f
end

-- Draws text item `t` in box `box` under affine `m` (node to canvas), in
-- `color`, with `text_opts(t, color, align, transform)` (speed.luau's).
-- `ly` is the first line's top (vertical alignment applied). True when drawn.
function M.text(c: any, t: any, box: any, m: any, color: string, ly: number, text_opts: (any, string, string, any?) -> any): boolean
	if not M.wanted(t) then
		return false
	end
	local lines = M.lines(c, t)
	if #lines == 0 then
		return true
	end
	local lh = t.lh or (t.size or 14) * 1.3
	local size = t.size or 14
	local turned = not (math.abs(m.b) < 1e-9 and math.abs(m.c) < 1e-9 and math.abs(m.a - 1) < 1e-9 and math.abs(m.d - 1) < 1e-9)
	local transform = if turned then { m.a, m.b, m.c, m.d, m.e, m.f } else nil
	local scale = math.sqrt(math.abs(m.a * m.d - m.b * m.c))
	local W = if t.wrap then t.wrap else box.w
	local k = if type(t.slant) == "number" and t.slant ~= 0 then math.tan(math.rad(-math.clamp(t.slant, -60, 60))) else 0
	local function put(s: string, x: number, y: number)
		if s == "" then
			return
		end
		if k ~= 0 then
			-- x' = x - k (y - baseline), then the node's map
			local yb = y + lh / 2 + size * 0.35
			local o = table.clone(text_opts(t, color, "start", { m.a, m.b, m.c - k * m.a, m.d - k * m.b, m.e + k * yb * m.a, m.f + k * yb * m.b }))
			o.width = nil
			o.align = "start"
			c:text(s, x, y, o)
			return
		end
		local o = table.clone(text_opts(t, color, "start", transform))
		o.width = nil
		o.align = "start"
		if turned then
			c:text(s, x, y, o)
		else
			local X, Y = map(m, x, y)
			c:text(s, X, Y, o)
		end
	end
	local thick = math.max(size / 16, 0.75)
	local function rule(x1: number, x2: number, y: number)
		if x2 - x1 <= 0 then
			return
		end
		local X1, Y1 = map(m, x1, y)
		local X2, Y2 = map(m, x2, y)
		pcall(c.line, c, X1, Y1, X2, Y2, color, thick * scale)
	end
	for i, ln in lines do
		local y = ly + (i - 1) * lh
		local x0 = 0
		local justify = t.align == "justify" and t.wrap ~= nil and not ln.last and #ln.words > 1
		local ink = ln.w
		if justify then
			local sum = 0
			for _, w in ln.words do
				sum += w.w
			end
			local gap = (W - sum) / (#ln.words - 1)
			local x = 0
			for _, w in ln.words do
				put(w.s, x, y)
				x += w.w + gap
			end
			ink = W
		else
			if t.align == "center" then
				x0 = (W - ln.w) / 2
			elseif t.align == "right" then
				x0 = W - ln.w
			end
			put(ln.s, x0, y)
		end
		-- Rules: the ink box sits in the middle of its line (half leading);
		-- the baseline about 0.35 em below the middle.
		local mid = y + lh / 2
		if t.under then
			rule(x0, x0 + ink, mid + size * 0.43)
		end
		if t.strike then
			rule(x0, x0 + ink, mid + size * 0.07)
		end
	end
	return true
end

function M.clear()
	table.clear(cache)
	cached = 0
end

return M
