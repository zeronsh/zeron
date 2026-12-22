--!nonstrict
-- Lane 09: a document's font opt-out wherever it sits in the .the format's list.
-- An installable face in the first slot whose valid opt-out comes after
-- 4096 other entries (stale or malformed), in a sparse or keyed list, or on
-- a url another style shares, must stay out of every copy after import, an
-- edit, and a ZIP or loose save, with either writer mode. Controls: the same
-- entry at slot 4096, no opt-out at all, and fonts cut at 4096 faces.
-- Synthetic fixtures only (type_fixtures), an in-memory database.
local DesignFile = require("../engine/design_file")
local TF = require("../engine/type_fonts")
local Sfnt = require("../engine/type_sfnt")
local F = require("./type_fixtures")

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

local function deep(v: any): any
	if type(v) ~= "table" then
		return v
	end
	local o = {}
	for k, x in v do
		o[k] = deep(x)
	end
	return o
end
local function warned(ws: any, part: string): boolean
	for _, w in ws or {} do
		if has(w, part) then
			return true
		end
	end
	return false
end

local OPEN = "fonts/Open.ttf"
local NEW_ENTRY = { name = "Open", url = OPEN, weight = 400, italic = false, nth = 1 }
local OLD_ENTRY = { url = OPEN, weight = 400, italic = false }

-- a design file as a person's file could have it: Open 400 first (and Open 700 on the
-- same file when shared), fonts grouped (earlier Lab builds) or flat (version 2.0.2)
local function design_file_file(flat: boolean, shared: boolean, optout: any, fonts_before: { any }?): any
	local fonts = {}
	for _, e in fonts_before or {} do
		table.insert(fonts, e)
	end
	if flat then
		table.insert(fonts, { name = "Open", url = OPEN })
		if shared then
			table.insert(fonts, { name = "Open", url = OPEN, weight = 700 })
		end
	else
		local styles = { { url = OPEN, weight = 400, italic = false } }
		if shared then
			table.insert(styles, { url = OPEN, weight = 700, italic = false })
		end
		table.insert(fonts, { name = "Open", styles = styles })
	end
	return { version = "2.26", fonts = fonts, zeron = { typeFontOptOut = optout }, children = {
		{ type = "frame", id = "f", width = 200, height = 80, children = {
			{ type = "text", id = "t", content = "Open", fontFamily = "Open", fontWeight = 400 },
		} },
	} }
end

local n = 0
local OPEN_BYTES = nil
-- import, edit, then a ZIP save and a loose save (03's file_prepare with
-- assets: the standalone text plus the bundle beside it); what travels?
local function run(file: any, flat_save: boolean): any
	n += 1
	local design, warns = DesignFile.fromDesignFile(deep(file))
	local d = { did = `cap{n}`, doc = design }
	TF.link_assets(d, { { url = OPEN, data = F.ttf_open } })
	TF.bind(d)
	local key = TF.links(d.did)[OPEN]
	OPEN_BYTES = OPEN_BYTES or (key and store.get("type_font_files", key).data)
	-- an edit
	if type(d.doc.children) == "table" and d.doc.children[1] then
		d.doc.children[1].x = 10
	end
	local out = { warns = warns, carried = {}, kept_optout = false, styles = 0 }
	for _, fam in d.doc.fonts or {} do
		out.styles += #(fam.styles or {})
	end
	local function note(where: string, b64: any)
		if b64 ~= nil and b64 == OPEN_BYTES then
			table.insert(out.carried, where)
		end
	end
	TF.FLAT_FONTS = flat_save
	local zip, files = DesignFile.toDesignFile(d.doc, { vuMeta = false }), {}
	TF.export_design_file(d, zip, true, files, {}, {})
	local standalone = DesignFile.toDesignFile(d.doc, { vuMeta = false })
	TF.export_design_file(d, standalone, false, {}, {}, {})
	TF.FLAT_FONTS = false
	for _, f in files do
		note("ZIP " .. tostring(f.name), f.base64 or (TF.get(f.font) or {}).base64)
	end
	for _, f in TF.bundle(d.did, d.doc) do
		note("loose " .. tostring(f.path), f.base64)
	end
	note("HTML", if has(TF.font_face_css(d.did, d.doc, { use = "view" }), OPEN_BYTES or "\0") then OPEN_BYTES else nil)
	for _, e in (zip.zeron and zip.zeron.typeFontOptOut) or {} do
		out.kept_optout = out.kept_optout or e.url == OPEN
	end
	-- and the saved ZIP opened again
	local again = DesignFile.fromDesignFile(deep(zip))
	local d2 = { did = `cap{n}b`, doc = again }
	TF.link_assets(d2, { { url = OPEN, data = F.ttf_open } })
	TF.bind(d2)
	for _, f in TF.bundle(d2.did, d2.doc) do
		note("reopened " .. tostring(f.path), f.base64)
	end
	return out
end

local function stale(count: number): { any }
	local list = {}
	for i = 1, count do
		table.insert(list, { name = "Gone", url = `fonts/stale-{i}.ttf`, weight = 400, italic = false, nth = 1 })
	end
	return list
end
local function junk(count: number): { any }
	local list = {}
	for i = 1, count do
		table.insert(list, if i % 3 == 0 then "junk" elseif i % 3 == 1 then { url = i } else { url = OPEN, weight = "400", italic = false })
	end
	return list
end
local function with(list: { any }, e: any): { any }
	local o = table.clone(list)
	table.insert(o, e)
	return o
end

local CASES = {
	{ what = "a new-form opt-out at slot 4097 after 4096 stale entries", list = with(stale(4096), NEW_ENTRY) },
	{ what = "an older entry at slot 4097 after 4096 stale entries", list = with(stale(4096), OLD_ENTRY) },
	{ what = "an opt-out at slot 4097 after 4096 malformed entries", list = with(junk(4096), NEW_ENTRY) },
	{ what = "an opt-out at slot 20001 after 20000 stale entries", list = with(stale(20000), NEW_ENTRY) },
	{ what = "an opt-out in a sparse list (slots 1 and 5000)", list = { [1] = stale(1)[1], [5000] = NEW_ENTRY } },
	{ what = "an opt-out in a list with another key", list = { stale(1)[1], NEW_ENTRY, extra = true } },
	{ what = "an opt-out under a string key", list = { open = NEW_ENTRY } },
	{ what = "control: the opt-out at slot 4096 after 4095 stale entries", list = with(stale(4095), NEW_ENTRY) },
	{ what = "control: the opt-out alone", list = { NEW_ENTRY } },
}
for _, c in CASES do
	for _, flat_in in { false, true } do
		for _, shared in { false, true } do
			for _, flat_save in { false, true } do
				local label = `{c.what}; {if flat_in then "flat" else "grouped"} fonts{if shared then ", url shared by 700" else ""}; saved {if flat_save then "flat" else "grouped"}`
				local r = run(design_file_file(flat_in, shared, c.list), flat_save)
				check(r.styles == (if shared then 2 else 1) and #r.carried == 0, `{label}: Open's bytes stay out of every copy ({table.concat(r.carried, ", ")})`)
				check(r.kept_optout, `{label}: the saved copy keeps the opt-out`)
				check(not warned(r.warns, "only the first"), `{label}: no opt-out is cut`)
			end
		end
	end
end
-- the warnings say what was not applied, and nothing more
do
	local _, ws = DesignFile.fromDesignFile(deep(design_file_file(false, false, with(stale(4096), NEW_ENTRY))))
	check(warned(ws, "4096 matched no font"), "4096 stale entries are counted as matching no font")
	local _, ws2 = DesignFile.fromDesignFile(deep(design_file_file(false, false, { [1] = stale(1)[1], [5000] = NEW_ENTRY })))
	check(warned(ws2, "1 matched no font"), "a sparse list: its stale entry is counted, its valid one applied")
end

-- controls: no opt-out, Open travels (the test sees bytes when they go)
for _, flat_in in { false, true } do
	for _, flat_save in { false, true } do
		local r = run(design_file_file(flat_in, false, nil), flat_save)
		local zip_seen = false
		for _, w in r.carried do
			zip_seen = zip_seen or has(w, "ZIP")
		end
		check(zip_seen and #r.carried >= 3, `control, no opt-out ({if flat_in then "flat" else "grouped"}, saved {if flat_save then "flat" else "grouped"}): Open is carried ({table.concat(r.carried, ", ")})`)
	end
end
-- malformed font slots before Open: Open is still read, and its opt-out holds
do
	local before = {}
	for i = 1, 5000 do
		table.insert(before, if i % 2 == 0 then "junk" else { name = i, url = "fonts/x.ttf" })
	end
	for _, flat_in in { false, true } do
		local r = run(design_file_file(flat_in, false, { NEW_ENTRY }, before), false)
		check(r.styles == 1 and #r.carried == 0 and r.kept_optout, `5000 malformed font slots before Open ({if flat_in then "flat" else "grouped"}): Open read, opted out, carried nowhere ({table.concat(r.carried, ", ")})`)
	end
	-- 4096 valid faces before Open: Open is past the face limit, so never read nor carried
	local many = {}
	for i = 1, 4096 do
		table.insert(many, { name = "Many", url = `fonts/m{i}.ttf` })
	end
	local r = run(design_file_file(true, false, nil, many), false)
	check(#r.carried == 0 and warned(r.warns, "only the first 4096 faces read"), "past the 4096-face limit a face is not read, so nothing of it travels, and it is said")
end

print(if failures == 0 then "p09 optout cap: all passed" else `p09 optout cap: {failures} failed`)
if failures > 0 then
	error("failures")
end
