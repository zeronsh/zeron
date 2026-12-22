--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Lane 09: an import whose opt-out list cannot be applied, and long family
-- names in the opt-out indexes.
-- (1) apply_optout raising before it marks anything, and partway (after
--     marking some faces): the import fails closed, says so, and no custom
--     font of that document travels (ZIP, loose, HTML), then or after a save
--     and reopen; the same if withholding raises too.
-- (2) A long family name shared by many styles: the indexes hold it once,
--     not once per style, and every style is still found.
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

-- ── (1) apply_optout raising during an import ──
do
	local FACES = {
		{ name = "Alpha", url = "fonts/Alpha.ttf", data = F.ttf_open, opted = true },
		{ name = "Beta", url = "fonts/Beta.ttf", data = F.ttf_editable, opted = true },
		{ name = "Gamma", url = "fonts/Gamma.ttf", data = F.ttf, opted = false },
	}
	local b64 = {}
	for _, f in FACES do
		b64[f.name] = bytes_of(f.url, f.data)
	end
	local function link(d: any)
		local files = {}
		for _, fam in d.doc.fonts or {} do
			for _, st in fam.styles or {} do
				for _, f in FACES do
					if f.name == fam.name then
						table.insert(files, { url = st.url, data = f.data })
					end
				end
			end
		end
		TF.link_assets(d, files)
		TF.bind(d)
	end
	local function fdoc(): any
		local fonts, kids = {}, {}
		for i, f in FACES do
			table.insert(fonts, { name = f.name, styles = { { url = f.url, weight = 400, italic = false, bundle = if f.opted then false else nil } } })
			table.insert(kids, { type = "text", id = `t{i}`, content = f.name, fontFamily = f.name, fontWeight = 400 })
		end
		return { children = { { type = "frame", id = "f", width = 200, height = 60, children = kids } }, fonts = fonts }
	end
	local real_apply, real_withhold = TF.apply_optout, TF.withhold_all
	local calls = 0
	local faults = {
		none = nil,
		before = function()
			calls += 1
			error("injected before any entry")
		end,
		partway = function(fonts, list)
			calls += 1
			real_apply(fonts, { list[1] }) -- (the first opt-out marked, then it raises)
			error("injected partway")
		end,
	}
	-- save with one writer and mode, through JSON text, then open it again
	-- (with `fault` standing in for apply_optout while it opens)
	local function cycle(d: any, via: string, flat: boolean, fault: any, withhold_fails: boolean): (any, { string })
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
		if fault then
			TF.apply_optout = fault
		end
		if withhold_fails then
			TF.withhold_all = function()
				error("injected in withholding")
			end
		end
		local ok, doc, warns = pcall(DesignFile.fromDesignFile, J.decode(text))
		TF.apply_optout, TF.withhold_all = real_apply, real_withhold
		assert(ok, doc)
		n += 1
		local back = { did = `fail{n}`, doc = doc }
		link(back)
		return back, warns or {}
	end
	local function said(ws: { string }): boolean
		for _, w in ws do
			if has(w, "Font opt-outs could not be applied") and has(w, "no custom font is bundled") then
				return true
			end
		end
		return false
	end
	local function where(d: any): (string, number)
		local parts, total = {}, 0
		for _, f in FACES do
			local t = travels(d, b64[f.name])
			total += #t
			table.insert(parts, `{f.name}: {table.concat(t, ",")}`)
		end
		return table.concat(parts, "; "), total
	end
	for _, mode in { "before", "partway", "none" } do
		for _, via in { SavedNames.KEY, "file" } do
			for _, flat in { true, false } do
				for _, withhold_fails in (if mode == "none" then { false } else { false, true }) do
					n += 1
					local d = { did = `src{n}`, doc = fdoc() }
					link(d)
					local label = `{mode}, {via} writer, saved {if flat then "flat" else "grouped"}{if withhold_fails then ", withholding raising too" else ""}`
					calls = 0
					local back, ws = cycle(d, via, flat, faults[mode], withhold_fails)
					local at, total = where(back)
					if mode == "none" then
						local a, g = travels(back, b64.Alpha), travels(back, b64.Gamma)
						check(#a == 0 and #travels(back, b64.Beta) == 0 and #g >= 2 and not said(ws), `{label}: control, the opted-out faces stay home and the other travels ({at})`)
					else
						check(calls == 1, `{label}: the fault ran in the import ({calls})`)
						check(said(ws), `{label}: the failure is said ({table.concat(ws, " | ")})`)
						check(total == 0, `{label}: no custom font travels after it ({at})`)
						local all = true
						for _, fam in back.doc.fonts or {} do
							for _, st in fam.styles do
								all = all and st.bundle == false
							end
						end
						check(all, `{label}: {if withhold_fails then "the fonts are dropped" else "every style is opted out"}`)
						-- saved again and reopened with nothing raising: still none travels
						local again = cycle(back, via, flat, nil, false)
						local at2, total2 = where(again)
						check(total2 == 0, `{label}: after a save and reopen, still none travels ({at2})`)
					end
				end
			end
		end
	end
end

-- ── (2) a long family name shared by many styles ──
do
	local NAME = string.rep("N", 65536)
	local STYLES = 256
	local function fonts(opt: boolean): any
		local styles = {}
		for i = 1, STYLES do
			table.insert(styles, { url = `fonts/S{i}.ttf`, weight = 100 + i, italic = i % 2 == 0, bundle = if opt then false else nil })
		end
		return { { name = NAME, styles = styles } }
	end
	collectgarbage("collect")
	local k0 = collectgarbage("count")
	local _, entries = TF.design_file_fonts(fonts(true))
	local k1 = collectgarbage("count")
	check(entries and #entries == STYLES, `design_file_fonts: an entry for each of {STYLES} opted-out styles`)
	check(k1 - k0 < 4096, string.format("design_file_fonts: the 64 KiB name is not copied per style (%.0f KiB allocated, under 4096)", k1 - k0))
	local f = fonts(false)
	collectgarbage("collect")
	k0 = collectgarbage("count")
	local warns = TF.apply_optout(f, entries)
	k1 = collectgarbage("count")
	local marked = 0
	for _, st in f[1].styles do
		marked += if st.bundle == false then 1 else 0
	end
	check(marked == STYLES and #warns == 0, `apply_optout: each of the {STYLES} styles found by its entry ({marked})`)
	check(k1 - k0 < 4096, string.format("apply_optout: the 64 KiB name is not copied per style (%.0f KiB allocated, under 4096)", k1 - k0))
	-- an older entry (no nth) naming the family still finds its face, and a
	-- name one byte off finds none
	local g = fonts(false)
	TF.apply_optout(g, { { name = NAME, url = "fonts/S7.ttf", weight = 107, italic = false } })
	check(g[1].styles[7].bundle == false and g[1].styles[8].bundle == nil, "an older entry naming the long family finds its face only")
	local h = fonts(false)
	local w2 = TF.apply_optout(h, { { name = NAME .. "x", url = "fonts/S7.ttf", weight = 107, italic = false, nth = 1 } })
	check(h[1].styles[7].bundle == nil and has(w2[1], "1 matched no font"), "a name one byte longer finds nothing, and is counted")
end

print(if failures == 0 then "p09 optfail: all passed" else `p09 optfail: {failures} failed`)
if failures > 0 then
	error("failures")
end
