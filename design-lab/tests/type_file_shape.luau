--!strict
-- Reading the `fonts` a design file was written with, in either of lane 09's writer
-- forms, so a serialization check holds for whichever writer ran:
--   grouped: { { name, styles = { { url, weight, italic, axes } } } }
--   flat (version 2.0.2, TypeFonts.FLAT_FONTS): one entry per face,
--     { name, url, weight (a wght pair { lo, hi } for a range), style, axes },
--     families sorted by name.
-- modes(TF) gives the built default first (run untouched), then the other
-- writer; run(TF, flat, fn) sets the writer for fn and puts it back.
local M = {}

-- "grouped", "flat", "none" (no list or an empty one), "mixed" (both forms in
-- one list) or "bad" (an entry that is neither)
function M.shape(fonts: any): string
	if type(fonts) ~= "table" or fonts[1] == nil then
		return "none"
	end
	local g, f = 0, 0
	for _, e in fonts do
		if type(e) ~= "table" or type(e.name) ~= "string" then
			return "bad"
		elseif type(e.styles) == "table" and e.url == nil and e.weight == nil then
			g += 1
		elseif e.styles == nil and type(e.url) == "string" then
			f += 1
		else
			return "bad"
		end
	end
	return if f == 0 then "grouped" elseif g == 0 then "flat" else "mixed"
end

function M.want(flat: boolean): string
	return if flat then "flat" else "grouped"
end

-- The n-th written face of a family (1 when n is nil), read the same way from
-- either form: { url, weight, italic, axes, raw } with raw the entry as written
-- (a weight pair reads as its first value, as the format's reader does); nil if none.
function M.face(fonts: any, family: string, n: number?): any
	local want, i = n or 1, 0
	for _, e in (if type(fonts) == "table" then fonts else {}) do
		if type(e) == "table" and e.name == family then
			if type(e.styles) == "table" then
				for _, st in e.styles do
					i += 1
					if i == want then
						return { url = st.url, weight = st.weight or 400, italic = st.italic == true, axes = st.axes, raw = st }
					end
				end
			else
				i += 1
				if i == want then
					local w = e.weight
					return { url = e.url, weight = if type(w) == "table" then w[1] else (w or 400), italic = e.style == "italic", axes = e.axes, raw = e }
				end
			end
		end
	end
	return nil
end

-- Every written face in either form, in written order.
function M.faces(fonts: any): { any }
	local out = {}
	for _, e in (if type(fonts) == "table" then fonts else {}) do
		if type(e) == "table" and type(e.styles) == "table" then
			for _, st in e.styles do
				table.insert(out, { family = e.name, raw = st })
			end
		elseif type(e) == "table" then
			table.insert(out, { family = e.name, raw = e })
		end
	end
	return out
end

-- The built default first, then the other writer.
function M.modes(TF: any): { boolean }
	local built = TF.FLAT_FONTS == true
	return { built, not built }
end

-- "grouped writer (built)" / "flat writer" etc., for check messages; built is
-- the default read before any run
function M.label(built: boolean, flat: boolean): string
	return M.want(flat) .. " writer" .. (if built == flat then " (built)" else "")
end

-- fn with the writer set to `flat`; the built value is left untouched when it
-- already is, and put back after either way (errors pass through).
function M.run(TF: any, flat: boolean, fn: () -> ())
	local was = TF.FLAT_FONTS
	if (was == true) == flat then
		fn()
		return
	end
	TF.FLAT_FONTS = flat
	local ok, err = pcall(fn)
	TF.FLAT_FONTS = was
	if not ok then
		error(err, 0)
	end
end

return M
