--!strict
-- A stroke's dash pattern (the file format `strokeDash`, stored as `dashPattern`) as the
-- canvas and CSS draw it: numbers of at least 0, an odd count repeated once
-- (SVG's rule: [4] is 4 on, 4 off; [4, 2, 1] is 4 2 1 4 2 1), nil when it
-- draws a solid line (empty or all gaps of 0). At most 16 entries.

local M = {}

M.MAX = 16

function M.normalize(v: any): { number }?
	if type(v) ~= "table" then
		return nil
	end
	local out = {}
	local sum = 0
	for i, d in v do
		if type(i) ~= "number" or i > M.MAX then
			continue
		end
		local n = if type(d) == "number" and d == d and d < math.huge then math.max(d, 0) else 0
		table.insert(out, n)
		sum += n
	end
	if #out == 0 or sum <= 0 then
		return nil
	end
	if #out % 2 == 1 then
		local n = #out
		for i = 1, n do
			table.insert(out, out[i])
		end
	end
	-- Every gap of 0: still a solid line.
	local off = 0
	for i, d in out do
		if i % 2 == 0 then
			off += d
		end
	end
	-- (Dashes of 0 with gaps are kept: round caps draw them as dots.)
	if off <= 0 then
		return nil
	end
	return out
end

-- Text for the inspector's custom field: "4 2 1 2".
function M.format(v: any): string
	if type(v) ~= "table" then
		return ""
	end
	local parts = {}
	for _, d in v do
		if type(d) == "number" then
			local r = math.floor(d * 100 + 0.5) / 100
			table.insert(parts, if r == math.floor(r) then tostring(math.floor(r)) else tostring(r))
		end
	end
	return table.concat(parts, " ")
end

-- Typed text ("4 2", "4,2,1 2") as a pattern to store, or nil for solid,
-- or false when it can't be read.
function M.parse(text: string): ({ number }? | boolean)
	local out = {}
	for word in string.gmatch(text, "[^%s,;]+") do
		local n = tonumber(word)
		if not n or n ~= n or n < 0 or n > 10000 then
			return false
		end
		table.insert(out, n)
		if #out > M.MAX then
			return false
		end
	end
	if #out == 0 then
		return nil
	end
	if not M.normalize(out) then
		return nil
	end
	return out
end

-- SVG presentation attributes for a scene stroke (engine/scene `stroke`): its dash array, cap and
-- join, each only when set. Empty for a plain solid stroke, so such paths export as before.
function M.svg_attrs(st: any): string
	if type(st) ~= "table" then
		return ""
	end
	local out = ""
	if type(st.dash) == "table" and #st.dash > 0 then
		out ..= ` stroke-dasharray="{M.format(st.dash)}"`
	end
	if st.cap == "round" or st.cap == "square" then
		out ..= ` stroke-linecap="{st.cap}"`
	end
	if st.join == "round" or st.join == "bevel" then
		out ..= ` stroke-linejoin="{st.join}"`
	end
	return out
end

return M
