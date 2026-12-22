--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 09: how a document's font opt-outs are keyed and serialized.
-- (1) A face with weight 0: the format's flat writer leaves weight 0 out, so it
--     reads back as 400; its opt-out must still find it.
-- (2) Family names and urls holding NUL: two different faces must never
--     share an opt-out's key, whatever the family order, through JSON and
--     both writers (engine/design_file's converter and export_design_file).
-- (3) Measured: opt-out and font lists as large as the 24 MiB design file input
--     allows, mostly malformed, with a valid opt-out last.
-- Synthetic fixtures only (type_fixtures), an in-memory database.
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
local function show(s: string): string
	return (string.gsub(s, "%z", "\\0"))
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
-- save with one writer and mode, through JSON text, then open it again with
-- the same files beside it
local function cycle(d: any, via: string, flat: boolean, data_for: (string) -> string): any
	TF.FLAT_FONTS = flat
	local data
	if via == SavedNames.KEY then
		data = DesignFile.toDesignFile(d.doc)
	else
		data = DesignFile.toDesignFile(d.doc, { vuMeta = false })
		TF.export_design_file(d, data, false, {}, {}, {})
	end
	TF.FLAT_FONTS = false
	local text = J.encode(data)
	n += 1
	local back = { did = `keys{n}`, doc = DesignFile.fromDesignFile(J.decode(text)) }
	-- (each family's file beside the copy, under whatever url the copy wrote:
	-- a url the native reader can't open is pointed at its bundled name)
	local files = {}
	for _, f in back.doc.fonts or {} do
		for _, st in f.styles or {} do
			table.insert(files, { url = st.url, data = data_for(f.name) })
		end
	end
	TF.link_assets(back, files)
	TF.bind(back)
	return back
end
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
local function style(d: any, fam: string): any
	for _, f in d.doc.fonts or {} do
		if f.name == fam then
			return f.styles[1]
		end
	end
	return nil
end

-- ── (1) weight 0 ──
do
	local ZERO = "fonts/Zero.ttf"
	local zb = bytes_of(ZERO, F.ttf_open)
	local imported = DesignFile.fromDesignFile(J.decode(J.encode({ version = "2.26", fonts = { { name = "Zero", url = ZERO, weight = 0 } }, children = {} })))
	check(imported.fonts and imported.fonts[1].styles[1].weight == 0, "a flat design file face with weight 0 imports as weight 0 (the format's reader keeps it too)")
	local grouped = DesignFile.fromDesignFile(J.decode(J.encode({ version = "2.26", fonts = { { name = "Zero", styles = { { url = ZERO, weight = 0 } } } }, children = {} })))
	check(grouped.fonts and grouped.fonts[1].styles[1].weight == 0, "so does a grouped one")
	local function zdoc(opt: boolean, sibling: boolean): any
		local styles = { { url = ZERO, weight = 0, italic = false, bundle = if opt then false else nil } }
		if sibling then
			table.insert(styles, { url = ZERO, weight = 400, italic = false })
		end
		return { children = { { type = "frame", id = "f", width = 100, height = 40, children = {
			{ type = "text", id = "t", content = "Z", fontFamily = "Zero", fontWeight = 400 },
		} } }, fonts = { { name = "Zero", styles = styles } } }
	end
	for _, via in { SavedNames.KEY, "file" } do
		for _, flat in { true, false } do
			for _, sibling in { false, true } do
				for _, opt in { true, false } do
					n += 1
					local d = { did = `zero{n}`, doc = zdoc(opt, sibling) }
					TF.link_assets(d, { { url = ZERO, data = F.ttf_open } })
					TF.bind(d)
					local label = `weight 0{if sibling then " beside a 400 on its file" else ""}, {via} writer, saved {if flat then "flat" else "grouped"}`
					for round = 1, 2 do
						d = cycle(d, via, flat, function()
							return F.ttf_open
						end)
						local t = travels(d, zb)
						local st = d.doc.fonts and d.doc.fonts[1].styles[1]
						if opt then
							check(#t == 0 and st and st.bundle == false, `{label}, reopened {round}x: the opted-out face stays opted out, its bytes travel nowhere ({table.concat(t, ", ")}; weight read {st and st.weight})`)
						else
							check(#t >= 2 and st and st.bundle == nil, `{label}, reopened {round}x: control, without the opt-out it travels ({table.concat(t, ", ")})`)
						end
					end
				end
			end
		end
	end
end

-- ── (2) NUL inside family names and urls ──
-- O = { "X", "p\0fonts/Real.ttf" } and V = { "X\0p", "fonts/Real.ttf" } (a
-- plain, readable url): joined with NUL both read "X\0p\0fonts/Real.ttf"
do
	local O = { name = "X", url = "p\0fonts/Real.ttf" }
	local V = { name = "X\0p", url = "fonts/Real.ttf" }
	local ob, vb = bytes_of(O.url, F.ttf_open), bytes_of(V.url, F.ttf_editable)
	local files = { { url = O.url, data = F.ttf_open }, { url = V.url, data = F.ttf_editable } }
	local function ndoc(opted: string, order: string): any
		local fo = { name = O.name, styles = { { url = O.url, weight = 400, italic = false, bundle = if opted == "O" then false else nil } } }
		local fv = { name = V.name, styles = { { url = V.url, weight = 400, italic = false, bundle = if opted == "V" then false else nil } } }
		return { children = { { type = "frame", id = "f", width = 100, height = 40, children = {
			{ type = "text", id = "a", content = "O", fontFamily = O.name, fontWeight = 400 },
			{ type = "text", id = "b", content = "V", fontFamily = V.name, fontWeight = 400 },
		} } }, fonts = if order == "OV" then { fo, fv } else { fv, fo } }
	end
	for _, opted in { "O", "V" } do
		for _, order in { "OV", "VO" } do
			for _, via in { SavedNames.KEY, "file" } do
				for _, flat in { true, false } do
					n += 1
					local d = { did = `nul{n}`, doc = ndoc(opted, order) }
					TF.link_assets(d, files)
					TF.bind(d)
					local label = `{opted} opted out, families {order}, {via} writer, saved {if flat then "flat" else "grouped"}`
					for round = 1, 2 do
						d = cycle(d, via, flat, function(fam: string)
							return if fam == O.name then F.ttf_open else F.ttf_editable
						end)
						local so, sv = style(d, O.name), style(d, V.name)
						local want_o, want_v = opted == "O", opted == "V"
						local to, tv = travels(d, ob), travels(d, vb)
						check(so and sv and (so.bundle == false) == want_o and (sv.bundle == false) == want_v,
							`{label}, reopened {round}x: the opt-out stays on its own face (O {so and so.bundle}, V {sv and sv.bundle})`)
						check((#to == 0) == want_o and (#tv == 0) == want_v,
							`{label}, reopened {round}x: only the opted-out face's bytes stay home (O: {table.concat(to, ",")}; V: {table.concat(tv, ",")})`)
					end
				end
			end
		end
	end
	-- the entries themselves, and hand-written ones of every form
	local fonts = function()
		return { { name = O.name, styles = { { url = O.url, weight = 400, italic = false } } }, { name = V.name, styles = { { url = V.url, weight = 400, italic = false } } } }
	end
	local _, oo = TF.design_file_fonts({ { name = O.name, styles = { { url = O.url, weight = 400, bundle = false } } }, { name = V.name, styles = { { url = V.url, weight = 400, bundle = false } } } })
	check(oo and #oo == 2 and oo[1].nth == 1 and oo[2].nth == 1, `each face counts its own place, not a shared one ({oo and oo[1].nth}, {oo and oo[2].nth})`)
	for _, e in {
		{ name = O.name, url = O.url, weight = 400, italic = false, nth = 1 },
		{ name = O.name, url = O.url, weight = 400, italic = false },
	} do
		local f = fonts()
		TF.apply_optout(f, { e })
		check(f[1].styles[1].bundle == false and f[2].styles[1].bundle == nil, `an entry naming O (${show(O.name)}, ${show(O.url)}{if e.nth then ", nth" else ", by name"}) marks O only`)
		local g = fonts()
		local ev = table.clone(e)
		ev.name, ev.url = V.name, V.url
		TF.apply_optout(g, { ev })
		check(g[1].styles[1].bundle == nil and g[2].styles[1].bundle == false, `and one naming V marks V only`)
	end
end

-- ── (3) measured: lists as large as a 24 MiB design file allows ──
-- "0," is the shortest malformed entry: 24 MiB holds about 12.5 million.
do
	local function list_of(count: number, last: any): { any }
		local t = table.create(count, 0)
		if last then
			table.insert(t, last)
		end
		return t
	end
	for _, count in { 1000000, 12500000 } do
		-- opt-outs: count malformed, then the valid one for the first face
		local fonts = { { name = "Open", styles = { { url = "fonts/Open.ttf", weight = 400, italic = false } } } }
		local list = list_of(count, { name = "Open", url = "fonts/Open.ttf", weight = 400, italic = false, nth = 1 })
		local t0 = os.clock()
		local warns = TF.apply_optout(fonts, list)
		local dt = os.clock() - t0
		print(string.format("time apply_optout: %d malformed entries then a valid one: %.3f s", count, dt))
		check(fonts[1].styles[1].bundle == false and has(warns[#warns], `{count} matched no font`), `{count} malformed opt-outs: the last, valid one applies; the rest counted in one warning`)
		check(dt < 2, string.format("within one 2 s service slice (%.3f s)", dt))
		-- fonts: count malformed entries, then one face
		local flist = list_of(count, { name = "Open", url = "fonts/Open.ttf" })
		t0 = os.clock()
		local grouped, fw = TF.from_design_file_fonts(flist)
		dt = os.clock() - t0
		local wbytes = 0
		for _, w in fw do
			wbytes += #w
		end
		print(string.format("time from_design_file_fonts: %d malformed entries then a face: %.3f s, %d warnings (%d bytes)", count, dt, #fw, wbytes))
		check(grouped and grouped[1].styles[1].url == "fonts/Open.ttf", `{count} malformed font entries: the face after them is read`)
		check(has(fw[#fw], `{count} entries skipped in all`), "and the total is said once")
		check(#fw <= 8 and wbytes < 4096, `the skips are counted, not one warning string per entry ({#fw} warnings, {wbytes} bytes)`)
		check(dt < 2, string.format("within one 2 s service slice (%.3f s)", dt))
		list, flist = nil, nil
	end
end

print(if failures == 0 then "p09 optkeys: all passed" else `p09 optkeys: {failures} failed`)
if failures > 0 then
	error("failures")
end
