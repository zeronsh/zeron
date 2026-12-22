--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 09: an older opt-out entry ({ url, weight, italic, name? }, as earlier
-- Lab builds and an experimental flat converter wrote) against a variable face
-- that the format's flat form reads back at its range's start: the face must stay home.
-- Exact matches first; then, only on that same file and italic (and family,
-- when the entry names one), the variable faces whose wght range holds the
-- weight. Never another file, never a malformed entry, nth entries unchanged.
-- Synthetic fixtures only (type_fixtures), an in-memory database, modest sizes.
local DesignFile = require("../engine/design_file")
local TF = require("../engine/type_fonts")
local Sfnt = require("../engine/type_sfnt")
local F = require("./type_fixtures")
local J = require("./p09_json")

local failures = 0
local function check(ok: any, what: string)
	if ok then
		print("ok   " .. what)
	else
		failures += 1
		print("FAIL " .. what)
	end
end
local function has(s: any, part: string): boolean
	return type(s) == "string" and string.find(s, part, 1, true) ~= nil
end
local function warned(ws: any, part: string): boolean
	for _, w in ws or {} do
		if has(w, part) then
			return true
		end
	end
	return false
end

local store = require("./type_fakedb").new()
local function fnv(s: string): string
	local h = 2166136261
	local i = 1
	while i <= #s do
		h = bit32.bxor(h, string.byte(s, i))
		h = (h * 16777619) % 4294967296
		i += if i < 262144 then 1 else 61
	end
	return string.format("p1-%08x%x", h, #s)
end
TF.init({
	db = store.db,
	load_font = function(src)
		local faces = Sfnt.faces(Sfnt.unb64(src.base64))
		return { faces[1].family }
	end,
}, { hash = fnv, webfonts = { loaded_keys = {} } })

local n = 0
local function bytes_of(url: string, data: string): string
	n += 1
	local probe = { did = `probe{n}`, doc = { children = {}, fonts = { { name = "P", styles = { { url = url, weight = 400 } } } } } }
	TF.link_assets(probe, { { url = url, data = data } })
	return store.get("type_font_files", TF.links(probe.did)[url]).data
end
local function travels(d: any, b64: string): { string }
	local out = {}
	local zip, files = DesignFile.toDesignFile(d.doc, { vuMeta = false }), {}
	TF.export_design_file(d, zip, true, files, {}, {})
	for _, f in files do
		if (f.base64 or (TF.get(f.font) or {}).base64) == b64 then
			table.insert(out, "ZIP")
		end
	end
	for _, f in TF.bundle(d.did, d.doc) do
		if f.base64 == b64 then
			table.insert(out, "loose")
		end
	end
	if has(TF.font_face_css(d.did, d.doc, { use = "view" }), b64) then
		table.insert(out, "HTML")
	end
	return out
end

-- V: the variable file (Sib 400 and 700 upright, 400 italic, all wght 100..900);
-- S: an unrelated static file; O: an unrelated variable file, same range
local V, S, O = "fonts/V.ttf", "fonts/S.ttf", "fonts/O.ttf"
local DATA = { [V] = F.ttf_open, [S] = F.ttf_editable, [O] = F.ttf }
local B64 = { [V] = bytes_of(V, DATA[V]), [S] = bytes_of(S, DATA[S]), [O] = bytes_of(O, DATA[O]) }
local function wght(): any
	return { { tag = "wght", start = 100, ["end"] = 900 } }
end
local function doc(): any
	return {
		children = { { type = "frame", id = "f", width = 200, height = 60, children = {
			{ type = "text", id = "a", content = "Sib", fontFamily = "Sib", fontWeight = 400 },
			{ type = "text", id = "b", content = "Plain", fontFamily = "Plain", fontWeight = 400 },
			{ type = "text", id = "c", content = "Other", fontFamily = "Other", fontWeight = 400 },
		} } },
		fonts = {
			{ name = "Sib", styles = {
				{ url = V, weight = 400, italic = false, axes = wght() },
				{ url = V, weight = 700, italic = false, axes = wght() },
				{ url = V, weight = 400, italic = true, axes = wght() },
			} },
			{ name = "Plain", styles = { { url = S, weight = 400, italic = false } } },
			{ name = "Other", styles = { { url = O, weight = 400, italic = false, axes = wght() } } },
		},
	}
end
local function open(data: any): (any, { string })
	local d, ws = DesignFile.fromDesignFile(J.decode(J.encode(data)))
	n += 1
	local back = { did = `leg{n}`, doc = d }
	local files = {}
	for _, fam in d.fonts or {} do
		for _, st in fam.styles or {} do
			if DATA[st.url] then
				table.insert(files, { url = st.url, data = DATA[st.url] })
			end
		end
	end
	TF.link_assets(back, files)
	TF.bind(back)
	return back, ws or {}
end
local function save(d: any, via: string, flat: boolean): any
	TF.FLAT_FONTS = flat
	local data
	if via == SavedNames.KEY then
		data = DesignFile.toDesignFile(d.doc)
	else
		data = DesignFile.toDesignFile(d.doc, { vuMeta = false })
		TF.export_design_file(d, data, false, {}, {}, {})
	end
	TF.FLAT_FONTS = false
	return data
end
local function marks(d: any): string
	local out = {}
	for _, fam in d.doc.fonts or {} do
		for i, st in fam.styles do
			if st.bundle == false then
				table.insert(out, `{fam.name}{i}{if st.italic then "i" else ""}`)
			end
		end
	end
	return table.concat(out, ",")
end
local function where(d: any): (string, { [string]: number })
	local parts, count = {}, {}
	for _, u in { V, S, O } do
		local t = travels(d, B64[u])
		count[u] = #t
		table.insert(parts, `{u}: {table.concat(t, ",")}`)
	end
	return table.concat(parts, "; "), count
end
local function home(d: any, label: string)
	local at, c = where(d)
	check(c[V] == 0 and c[S] >= 2 and c[O] >= 2, `{label}: the variable file stays home (ZIP, loose, HTML); the unrelated static and variable files travel ({at})`)
end

local LEG = { url = V, weight = 400, italic = false }
local lists = {
	array = function()
		return { table.clone(LEG) }
	end,
	keyed = function()
		return { a = table.clone(LEG) }
	end,
	named = function()
		local e = table.clone(LEG)
		e.name = "Sib"
		return { e }
	end,
}

-- ── (1) saved by the Lab (both writers), the opt-outs replaced by an older entry ──
for _, form in { "array", "keyed", "named" } do
	for _, via in { SavedNames.KEY, "file" } do
		for _, flat in { true, false } do
			n += 1
			local d = { did = `src{n}`, doc = doc() }
			TF.link_assets(d, { { url = V, data = DATA[V] }, { url = S, data = DATA[S] }, { url = O, data = DATA[O] } })
			TF.bind(d)
			local data = save(d, via, flat)
			data.zeron = data.zeron or {}
			data.zeron.typeFontOptOut = lists[form]()
			local label = `{form} older entry, {via} writer, saved {if flat then "flat" else "grouped"}`
			local back, ws = open(data)
			home(back, label)
			local m = marks(back)
			if flat then
				-- (read back at 100, both upright faces on V are the same to the flat form)
				check(m == "Sib1,Sib2" or m == "Sib2,Sib1", `{label}: the upright faces of V in its range, never the italic or another file ({m})`)
			else
				check(m == "Sib1", `{label}: the exact face first, alone ({m})`)
			end
			check(not warned(ws, "matched no font"), `{label}: nothing said dropped`)
			-- edited, saved (both modes) and reopened: still home
			for _, flat2 in { true, false } do
				local e = { did = `edit{n}{flat2}`, doc = back.doc }
				e.doc.children[1].children[1].content = "Sib edited"
				TF.link_assets(e, { { url = V, data = DATA[V] }, { url = S, data = DATA[S] }, { url = O, data = DATA[O] } })
				TF.bind(e)
				local again = open(save(e, via, flat2))
				home(again, `{label}, edited and saved {if flat2 then "flat" else "grouped"}, reopened`)
			end
		end
	end
end

-- ── (2) a flat file as the reference editor writes it: the weight pair with and without a wght axis ──
for _, axes in { true, false } do
	for _, form in { "array", "keyed", "named" } do
		local data = {
			version = "2.26",
			children = doc().children,
			fonts = {
				{ name = "Other", url = O, weight = { 100, 900 }, axes = if axes then wght() else nil },
				{ name = "Plain", url = S },
				{ name = "Sib", url = V, weight = { 100, 900 }, axes = if axes then wght() else nil },
				{ name = "Sib", url = V, style = "italic", weight = { 100, 900 }, axes = if axes then wght() else nil },
			},
			zeron = { typeFontOptOut = lists[form]() },
		}
		local label = `flat pair {if axes then "with" else "without"} a wght axis, {form} older entry`
		local back, ws = open(data)
		home(back, label)
		check(marks(back) == "Sib1", `{label}: the upright face on V only ({marks(back)})`)
		check(not warned(ws, "matched no font"), `{label}: nothing said dropped`)
		local again = open(save(back, SavedNames.KEY, true))
		home(again, `{label}, saved flat and reopened`)
	end
end

-- ── (3) what still matches nothing, and what stays exact ──
do
	local function with(list: any): (any, { string })
		local data = save({ did = "w", doc = doc() }, SavedNames.KEY, true)
		data.zeron = { typeFontOptOut = list }
		return open(data)
	end
	local back, ws = with({ { url = V, weight = 950, italic = false } })
	check(marks(back) == "" and warned(ws, "1 matched no font"), `a weight outside every range on the file: nothing, and said ({marks(back)})`)
	back, ws = with({ { url = V, weight = "400", italic = false }, { url = V, weight = 400 }, { url = V, italic = false } })
	check(marks(back) == "" and warned(ws, "3 matched no font"), `malformed older entries (weight a string, no italic, no weight): nothing ({marks(back)})`)
	back = with({ { url = V, weight = 400, italic = true } })
	check(marks(back) == "Sib3i", `italic: the italic face only ({marks(back)})`)
	back, ws = with({ { name = "Nope", url = V, weight = 400, italic = false } })
	check(marks(back) == "" and warned(ws, "1 matched no font"), `a family that isn't there: nothing ({marks(back)})`)
	back = with({ { url = O, weight = 400, italic = false } })
	check(marks(back) == "Other1", `the other variable file: its own face only ({marks(back)})`)
	back = with({ { url = V, weight = 100, italic = false } })
	check(marks(back) == "Sib1,Sib2", `the weight the flat form reads back (100): exact, as before ({marks(back)})`)
	-- a static face at that weight on the same file is matched exactly and
	-- alone; the variable faces only when nothing is exact
	local data = save({ did = "w", doc = doc() }, SavedNames.KEY, true)
	table.insert(data.fonts, { name = "Sib", url = V, weight = 500 })
	data.zeron = { typeFontOptOut = { { url = V, weight = 500, italic = false } } }
	back = open(data)
	check(marks(back) == "Sib4", `a static face on the file at that weight: exact, alone ({marks(back)})`)
	-- nth entries keep their own rules (a range entry by range and place)
	back, ws = with({ { name = "Sib", url = V, weight = 400, italic = false, range = { 100, 900 }, nth = 2 } })
	check(marks(back) == "Sib2", `an nth entry: its own place only ({marks(back)})`)
	back, ws = with({ { name = "Sib", url = V, weight = 400, italic = false, nth = 1 } })
	check(marks(back) == "" and warned(ws, "1 matched no font"), `an nth entry without its range does not fall back to ranges ({marks(back)})`)
end

-- ── (4) bounded: many narrow ranges on one file, many older entries in their gaps ──
do
	local styles, list = {}, {}
	for i = 1, 1000 do
		table.insert(styles, { url = V, weight = 2 * i, italic = false, axes = { { tag = "wght", start = 2 * i, ["end"] = 2 * i } } })
		table.insert(list, { url = V, weight = 2 * i + 1, italic = false })
	end
	table.insert(list, { url = V, weight = 1000, italic = false })
	local fonts = { { name = "Narrow", styles = styles } }
	local t0 = os.clock()
	local ws = TF.apply_optout(fonts, list)
	local dt = os.clock() - t0
	local marked = 0
	for _, st in styles do
		marked += if st.bundle == false then 1 else 0
	end
	check(marked == 1 and styles[500].bundle == false and warned(ws, "1000 matched no font"), `1000 entries in the gaps of 1000 ranges: only the one inside marks, the rest said ({marked})`)
	check(dt < 0.5, string.format("and quickly (%.3f s)", dt))
end

print(if failures == 0 then "p09 optlegacy: all passed" else `p09 optlegacy: {failures} failed`)
if failures > 0 then
	error("failures")
end
