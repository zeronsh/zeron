--!nonstrict
-- tests/file_check: a serialized design file `fonts` list read the way version 2.0.2 writes
-- it (flat: { name, url, style?, weight? = n | { lo, hi }, axes? }) and the
-- way earlier Lab builds wrote it (grouped: { name, styles = { { url, weight,
-- italic, axes, bundle? } } }), written apart from the code under test so a
-- test never checks design_file_deps with itself. A Design's own doc.fonts stays
-- grouped; only file data comes in both forms.
local F = {}

-- "flat", "grouped", "mixed" or "none"
function F.form(list: any): string
	local flat, grouped = false, false
	for _, e in (if type(list) == "table" then list else {}) do
		if type(e) == "table" and type(e.url) == "string" then
			flat = true
		elseif type(e) == "table" and type(e.styles) == "table" then
			grouped = true
		end
	end
	return if flat and grouped then "mixed" elseif flat then "flat" elseif grouped then "grouped" else "none"
end

-- { name, url, weight, range, italic, axes, bundle, raw } per face
function F.faces(list: any): { any }
	local out = {}
	for _, e in (if type(list) == "table" then list else {}) do
		if type(e) == "table" and type(e.name) == "string" and type(e.url) == "string" then
			local w, range = 400, nil
			if type(e.weight) == "number" then
				w = e.weight
			elseif type(e.weight) == "table" then
				w, range = e.weight[1], { e.weight[1], e.weight[2] }
			end
			table.insert(out, { name = e.name, url = e.url, weight = w, range = range, italic = e.style == "italic", axes = e.axes, raw = e })
		elseif type(e) == "table" and type(e.name) == "string" and type(e.styles) == "table" then
			for _, st in e.styles do
				if type(st) == "table" and type(st.url) == "string" then
					table.insert(out, { name = e.name, url = st.url, weight = st.weight or 400, italic = st.italic == true, axes = st.axes,
						bundle = st.bundle, raw = st })
				end
			end
		end
	end
	return out
end

-- The faces of one family, in order
function F.family(list: any, name: string): { any }
	local out = {}
	for _, f in F.faces(list) do
		if f.name == name then
			table.insert(out, f)
		end
	end
	return out
end

-- The url of a family's n-th face (default first), or nil
function F.url(list: any, name: string, n: number?): string?
	local f = F.family(list, name)[n or 1]
	return f and f.url
end

-- A grouped list (as a fixture states it) in version 2.0.2's flat file form, as
-- the format's writer makes it: a wght axis as the weight pair, 400 and upright
-- left out. `bundle` is not a file key and is dropped.
function F.flat(grouped: any): { any }
	local out = {}
	for _, fam in grouped do
		for _, st in fam.styles do
			local w = st.weight
			for _, a in st.axes or {} do
				if a.tag == "wght" then
					w = { a.start, a["end"] }
				end
			end
			local e = { name = fam.name, url = st.url }
			if st.italic then
				e.style = "italic"
			end
			if w ~= nil and w ~= 400 then
				e.weight = w
			end
			if st.axes then
				e.axes = st.axes
			end
			table.insert(out, e)
		end
	end
	return out
end

-- Whether the copy is in the writer's mode: flat when lane 09's writer is on
function F.in_mode(list: any, flat_on: boolean): boolean
	local f = F.form(list)
	return f == "none" or f == (if flat_on then "flat" else "grouped")
end

return F
