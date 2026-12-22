--!strict
-- Text contrast (WCAG 2.2) over the scene items the Canvas draws. Pure: no ui.
-- An item: { id, t = "text"|..., p = parent id, fill = { {k="solid", color="#rrggbb[aa]", op} }, op, text = {s, size, weight} }.
local M = {}

local function hexbyte(h: string, i: number): number
	return tonumber(string.sub(h, i, i + 1), 16) or 0
end

-- "#rgb", "#rrggbb" or "#rrggbbaa" to r, g, b in 0..1 and alpha.
function M.parse(color: any): (number?, number?, number?, number?)
	if type(color) ~= "string" or string.sub(color, 1, 1) ~= "#" then
		return nil
	end
	local h = string.sub(color, 2)
	if #h == 3 or #h == 4 then
		h = string.gsub(h, ".", "%0%0")
	end
	if #h ~= 6 and #h ~= 8 then
		return nil
	end
	if string.find(h, "[^%x]") then
		return nil
	end
	local a = if #h == 8 then hexbyte(h, 7) / 255 else 1
	return hexbyte(h, 1) / 255, hexbyte(h, 3) / 255, hexbyte(h, 5) / 255, a
end

local function channel(c: number): number
	return if c <= 0.04045 then c / 12.92 else ((c + 0.055) / 1.055) ^ 2.4
end

function M.luminance(r: number, g: number, b: number): number
	return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
end

function M.ratio(fg: { number }, bg: { number }): number
	local l1 = M.luminance(fg[1], fg[2], fg[3])
	local l2 = M.luminance(bg[1], bg[2], bg[3])
	if l1 < l2 then
		l1, l2 = l2, l1
	end
	return (l1 + 0.05) / (l2 + 0.05)
end

local function over(top: { number }, a: number, under: { number }): { number }
	return { top[1] * a + under[1] * (1 - a), top[2] * a + under[2] * (1 - a), top[3] * a + under[3] * (1 - a) }
end

-- The first solid paint of an item with its effective alpha, or nil.
local function solid(it: any): ({ number }?, number)
	for _, p in it.fill or {} do
		if p.k == "solid" then
			local r, g, b, a = M.parse(p.color)
			if r then
				return { r :: number, g :: number, b :: number }, (a :: number) * (p.op or 1) * (it.op or 1)
			end
		elseif p.k ~= nil then
			return nil, -1 -- an image, gradient or shader behind: unknown
		end
	end
	return nil, 0
end

-- Index the items of every root by id.
function M.items(roots: { any }): { [string]: any }
	local by = {}
	for _, root in roots or {} do
		for _, it in root.nodes or {} do
			if it.id then
				by[it.id] = it
			end
		end
	end
	return by
end

export type Check = { ratio: number?, aa: boolean?, aaa: boolean?, large: boolean, size: number, reason: string? }

function M.large(t: any): boolean
	local size = t.size or 14
	local weight = tonumber(t.weight) or 400
	return size >= 24 or (size >= 18.66 and weight >= 700)
end

-- Contrast of a text item against its ancestors' solid fills, over `canvas` (#rrggbb).
function M.check(by: { [string]: any }, id: string, canvas: string?): Check?
	local it = by[id]
	if not it or it.t ~= "text" or not it.text then
		return nil
	end
	local size = it.text.size or 14
	local large = M.large(it.text)
	local fg, fa = solid(it)
	if not fg then
		return { large = large, size = size, reason = if fa < 0 then "Text uses a gradient or image paint" else "Text has no solid paint" }
	end
	-- Collect the solid backgrounds from the nearest ancestor out, stop at an opaque one.
	local stack = {}
	local p = it.p
	local guard = 0
	while p and p ~= "" and by[p] and guard < 256 do
		guard += 1
		local bg, ba = solid(by[p])
		if ba < 0 then
			return { large = large, size = size, reason = "Background is an image, gradient or shader" }
		end
		if bg and ba > 0 then
			table.insert(stack, { bg, ba })
			if ba >= 0.999 then
				break
			end
		end
		p = by[p].p
	end
	local r, g, b = M.parse(canvas or "#ffffff")
	local base = { r or 1, g or 1, b or 1 }
	for i = #stack, 1, -1 do
		base = over(stack[i][1], math.min(stack[i][2], 1), base)
	end
	local seen = over(fg :: { number }, math.min(fa, 1), base)
	local ratio = M.ratio(seen, base)
	ratio = math.floor(ratio * 100 + 0.5) / 100
	return {
		ratio = ratio,
		aa = ratio >= (if large then 3 else 4.5),
		aaa = ratio >= (if large then 4.5 else 7),
		large = large,
		size = size,
	}
end

-- Text items below AA, in document order.
function M.failing(roots: { any }, canvas: string?): ({ string }, number)
	local by = M.items(roots)
	local bad, checked = {}, 0
	for _, root in roots or {} do
		for _, it in root.nodes or {} do
			if it.t == "text" and it.text and (it.text.s or "") ~= "" then
				local c = M.check(by, it.id, canvas)
				if c and c.ratio then
					checked += 1
					if not c.aa then
						table.insert(bad, it.id)
					end
				end
			end
		end
	end
	return bad, checked
end

function M.format(ratio: number): string
	return string.format("%.2f", ratio):gsub("0+$", ""):gsub("%.$", "") .. " : 1"
end

return M
