--!nonstrict
-- A text item laid out as the Canvas draws it (lane 22): lines broken where
-- zgx's shaper breaks them (at spaces, a word wider than the box by glyph),
-- each line centred on its line height the way cosmic-text places glyphs
-- (baseline = top + (lh - (ascent + descent)) / 2 + ascent), aligned left,
-- centre or right, letter spacing after each glyph. With a parsed face the
-- glyphs and kerning come from it; without, `measure` (zgx's shaper) gives
-- line widths and glyphs are left to the viewer's font. Pure.

local Geom = require("./vx_geom")

local M = {}

-- Fallback metrics of a face we don't have (ascent, descent in ems).
M.ASC, M.DESC = 0.93, 0.24

local function is_space(cp: number): boolean
	return cp == 32 or cp == 9 or cp == 0xA0 or cp == 0x3000
end

-- Glyphs of codepoints with a face: { {g, cp, adv} } and the width (points).
local function shape(cps: { number }, font: any, size: number, ls: number): ({ any }, number)
	local k = size / font.upm
	local out = table.create(#cps)
	local x = 0
	local prev = 0
	for _, cp in cps do
		local g = font:gid(cp)
		if prev ~= 0 then
			local kern = font:kern(prev, g) * k
			if kern ~= 0 and #out > 0 then
				out[#out].adv += kern
				x += kern
			end
		end
		local adv = font:advance(g) * k + ls
		table.insert(out, { g = g, cp = cp, adv = adv })
		x += adv
		prev = g
	end
	return out, x
end

local function width_of(cps: { number }, font: any?, size: number, ls: number, measure: any?, st: any): number
	if #cps == 0 then
		return 0
	end
	if font then
		local _, w = shape(cps, font, size, ls)
		return w
	end
	if measure then
		local s = utf8.char(table.unpack(cps))
		local ok, w = pcall(measure, s, { font = st.font, size = size, weight = st.weight, italic = st.italic, letter_spacing = if ls ~= 0 then ls else nil })
		if ok and type(w) == "number" then
			return w
		end
	end
	return #cps * size * 0.55 + #cps * ls
end

-- Lines of a paragraph wrapped at `wrap` (nil: no wrapping).
local function wrap_para(cps: { number }, wrap: number?, wf: ({ number }) -> number): { { number } }
	if not wrap or #cps == 0 then
		return { cps }
	end
	local lines = {}
	local line: { number } = {}
	local i = 1
	local n = #cps
	while i <= n do
		-- the next word with the spaces after it
		local j = i
		while j <= n and not is_space(cps[j]) do
			j += 1
		end
		local word_end = j - 1
		while j <= n and is_space(cps[j]) do
			j += 1
		end
		local word = table.move(cps, i, word_end, 1, {})
		local spaces = table.move(cps, word_end + 1, j - 1, 1, {})
		local trial = table.move(word, 1, #word, #line + 1, table.clone(line))
		if #line > 0 and wf(trial) > wrap + 0.01 then
			table.insert(lines, line)
			line = {}
			trial = word
		end
		if #line == 0 and wf(word) > wrap + 0.01 then
			-- a word wider than the box: by glyph
			local part: { number } = {}
			for _, cp in word do
				local t2 = table.clone(part)
				table.insert(t2, cp)
				if #part > 0 and wf(t2) > wrap + 0.01 then
					table.insert(lines, part)
					part = { cp }
				else
					part = t2
				end
			end
			trial = part
		end
		line = trial
		for _, cp in spaces do
			table.insert(line, cp)
		end
		i = j
	end
	table.insert(lines, line)
	return lines
end

-- { lines = { {cps, x, base, w, glyphs?} }, asc, desc } for item `it`
-- (its `text` and `box`), positions in the item's own space.
function M.layout(it: any, font: any?, measure: any?): any
	local t = it.text
	local box = it.box
	local size = t.size or 14
	local ls = t.ls or 0
	local lh = t.lh or size * 1.3
	local cps = Geom.codepoints(t.s or "")
	local function wf(list: { number }): number
		-- (trailing spaces hang past the edge)
		local n = #list
		while n > 0 and is_space(list[n]) do
			n -= 1
		end
		if n < #list then
			list = table.move(list, 1, n, 1, {})
		end
		return width_of(list, font, size, ls, measure, t)
	end
	local paras: { { number } } = { {} }
	for _, cp in cps do
		if cp == 10 then
			table.insert(paras, {})
		elseif cp ~= 13 then
			table.insert(paras[#paras], cp)
		end
	end
	local lines = {}
	for _, p in paras do
		for _, l in wrap_para(p, t.wrap, wf) do
			table.insert(lines, l)
		end
	end
	local asc, desc
	if font then
		asc, desc = font.ascent / font.upm * size, font.descent / font.upm * size
	else
		asc, desc = M.ASC * size, M.DESC * size
	end
	local th = t.th or (#lines * lh)
	local top = 0
	if t.valign == "middle" then
		top = (box.h - th) / 2
	elseif t.valign == "bottom" then
		top = box.h - th
	end
	local out = {}
	for i, l in lines do
		local w = wf(l)
		local x = 0
		if t.align == "center" then
			x = ((t.wrap or w) - w) / 2
			if not t.wrap then
				x = (box.w - w) / 2
			end
		elseif t.align == "right" then
			x = (if t.wrap then t.wrap else box.w) - w
		end
		local line_top = top + (i - 1) * lh
		local base = line_top + (lh - (asc + desc)) / 2 + asc
		local entry: any = { cps = l, x = x, base = base, w = w, top = line_top }
		if font then
			entry.glyphs = (shape(l, font, size, ls))
		end
		table.insert(out, entry)
	end
	return { lines = out, asc = asc, desc = desc, size = size, lh = lh }
end

-- The outline of laid-out text with a face, in the item's own space.
function M.outline(lay: any, font: any): { any }
	local cmds = {}
	local k = lay.size / font.upm
	for _, line in lay.lines do
		local x = line.x
		for _, gl in line.glyphs or {} do
			if not is_space(gl.cp) then
				for _, c in font:outline(gl.g) do
					local t = { c[1] }
					for j = 2, #c, 2 do
						t[j] = x + c[j] * k
						t[j + 1] = line.base - c[j + 1] * k
					end
					table.insert(cmds, t)
				end
			end
			x += gl.adv
		end
	end
	return cmds
end

-- Decoration lines (underline, strikethrough): { {x, y, w, thickness} }.
function M.decorations(lay: any, t: any): { any }
	local out = {}
	if not t.under and not t.strike then
		return out
	end
	local th = math.max(1, lay.size / 14)
	for _, line in lay.lines do
		if line.w > 0 then
			if t.under then
				table.insert(out, { line.x, line.base + lay.size * 0.1, line.w, th })
			end
			if t.strike then
				table.insert(out, { line.x, line.base - lay.size * 0.3, line.w, th })
			end
		end
	end
	return out
end

return M
