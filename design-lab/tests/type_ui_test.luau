--!nonstrict
-- The lane's window modules built with a fake `ui` (tests/type_ui.luau) and
-- the real Kit and Look: the Typography rows, the font picker, the Custom
-- fonts dialog (import, errors, rename, locate, save) and the palette rows
-- and keys. p09_typography_test.py runs it in a scratch copy whose
-- tab/pointer.luau and zeron.luau point at the fake.
local Fake = require("./type_ui")
local ui = Fake.ui
local Kit = require("../tab/kit")
local Look = require("../tab/look")
local Panel = require("../tab/type_panel")
local Dialog = require("../tab/type_fonts_dialog")
local Ext = require("../tab/ext/p09_typography")
local L = Look.of(true)

local failures = 0
local function check(ok: any, what: string)
	if ok then
		print("ok   " .. what)
	else
		failures += 1
		print("FAIL " .. what)
	end
end

local WGHT = { tag = "wght", start = 100, ["end"] = 900, default = 400 }
local WDTH = { tag = "wdth", start = 75, ["end"] = 125, default = 100 }
local function overview(extra)
	local r = {
		did = "d1",
		families = {
			{ family = "Brand", source = "document", label = "This document", variable = true, axes = { WGHT, WDTH }, instances = { { name = "Bold Condensed", coords = { wght = 700, wdth = 80 } } }, license = "SIL Open Font License 1.1", weights = { 400 } },
			{ family = "Inter", source = "bundled", label = "Bundled with Design Lab", weights = { 400, 700 } },
			{ family = "Georgia", source = "system", label = "Installed on this computer", weights = { 400, 700 } },
		},
		missing = { { family = "Ghost", layers = { "t2" }, weights = { 400 } } },
		document = {
			{ name = "Brand", styles = { { url = "font:doc-1", key = "doc-1", weight = 400, italic = false, status = "ready", axes = { WGHT, WDTH }, face = "Brand" } } },
			{ name = "Lab Font", styles = { { url = "fonts/the file format.ttf", weight = 700, italic = false, status = "missing" } } },
		},
		layers = 2,
	}
	for k, v in extra or {} do
		r[k] = v
	end
	return r
end
Fake.answers.type_fonts = function()
	return overview()
end

local updates, toasts = {}, {}
local function make_ctx(node)
	return {
		L = L, Kit = Kit, Look = Look,
		sel = { { id = node.id, node = node } },
		prop = function(k)
			return node[k], false
		end,
		resolve = function(v)
			return v
		end,
		update = function(p, label)
			table.insert(updates, { p = p, label = label })
		end,
		seg = function(o)
			return ui.div { id = o.id }
		end,
		dropdown = function(o)
			local d: any = { id = o.id }
			for i, it in o.items or {} do
				table.insert(d, ui.button { id = o.id .. "-" .. i, label = it.label, on_click = it.on_click })
			end
			return ui.div(d)
		end,
		sub = function(t)
			return ui.text { t }
		end,
		lead_icon = function(n)
			return Kit.icon(n, 13)
		end,
		source = { did = "d1", selection = ui.use_state({ node.id }) },
		n = 1,
		toast = function(t, b, tone)
			table.insert(toasts, { t = t, b = b, tone = tone })
		end,
	}
end
local function click(list, id)
	local n = Fake.find(list, id)
	assert(n, "no node " .. id)
	n.props.on_click()
end

-- ── the rows for a variable custom font ──
local node = { id = "t1", type = "text", fontFamily = "Brand", fontWeight = 400, fontSize = 16, fontVariations = { wdth = 90 } }
local ctx = make_ctx(node)
Panel.refresh("d1", true)
check(Panel.info:peek() and #Panel.info:peek().families == 3, "type_fonts answer kept")
local tree = Fake.render(Panel.rows(ctx))
for _, id in { "type-align", "text-align-left", "text-align-justify", "text-valign-bottom", "text-italic", "text-underline", "text-strike", "text-link", "type-family-detail", "type-axis-wght", "type-axis-wdth", "type-instance", "type-axes-reset", "type-source" } do
	check(Fake.find(tree, id) ~= nil, "row control " .. id)
end
check(Fake.find(tree, "type-missing") == nil, "no missing warning for a custom font")
local text = Fake.texts(tree)
check(string.find(text, "SIL Open Font License", 1, true) ~= nil, "licence shown")
click(tree, "text-align-justify")
check(updates[#updates].p.textAlign == "justify" and updates[#updates].label == "Text align", "justify sets textAlign")
click(tree, "text-align-left")
check(updates[#updates].p.textAlign == "__null", "left clears textAlign")
click(tree, "text-valign-middle")
check(updates[#updates].p.textAlignVertical == "middle", "vertical middle")
click(tree, "text-italic")
check(updates[#updates].p.fontStyle == "italic", "italic on")
click(tree, "text-underline")
check(updates[#updates].p.underline == true, "underline on")
click(tree, "text-strike")
check(updates[#updates].p.strikethrough == true, "strikethrough on")
click(tree, "type-instance-1")
local u = updates[#updates]
local p = if type(u.p) == "function" then u.p({ id = "t1", node = node }) else u.p
check(u.label == "Named style" and p.fontWeight == 700 and p.fontVariations.wdth == 80, "named style sets weight and width")
click(tree, "type-axes-reset")
check(updates[#updates].p.fontVariations == "__null" or (type(updates[#updates].p) == "function"), "reset clears the axes")

-- axis maths
check(Panel.axis_value(node, WGHT) == 400 and Panel.axis_value(node, WDTH) == 90, "axis values from weight and fontVariations")
check(Panel.axis_value({ fontSize = 200 }, { tag = "opsz", start = 8, ["end"] = 144 }) == 144, "opsz follows size, clamped")
local ap = Panel.axis_props(node, "wdth", 87.456)
check(ap.fontVariations.wdth == 87.46, "an axis coordinate is stored (2 decimals)")
check(Panel.axis_props(node, "wght", 650.4).fontWeight == 650, "weight axis writes fontWeight")
check(Panel.axis_props(node, "ital", 1).fontStyle == "italic", "ital axis writes fontStyle")

-- links
check(Panel.safe_link("https://example.com/a?b=1") and Panel.safe_link("mailto:a@b.co") and Panel.safe_link("#screen-2"), "safe links")
check(not Panel.safe_link("javascript:alert(1)") and not Panel.safe_link("https://a b") and not Panel.safe_link("data:text/html,x"), "unsafe links refused")

-- ── a missing font: warning and Replace ──
local ghost = { id = "t2", type = "text", fontFamily = "Ghost" }
local gctx = make_ctx(ghost)
Fake.answers.type_font_replace = function(a)
	return overview({ missing = {}, replaced = 1, from = a.from, to = a.to })
end
local gtree = Fake.render(Panel.rows(gctx))
check(Fake.find(gtree, "type-missing") ~= nil and string.find(Fake.texts(gtree), "Font not found", 1, true), "missing font warned")
check(Fake.find(gtree, "type-replace") ~= nil, "Replace opens a font picker")
local focused = nil
Fake.render(Panel.family(gctx)) -- (the font field, as props shows it above)
check(Panel.family_ref ~= nil, "the font field keeps a ref")
Panel.family_ref:set({ focus = function(_self, o)
	focused = o
end })
click(gtree, "type-font-inter")
local call = Fake.calls[#Fake.calls]
check(focused and focused.scroll == false, "after Replace, focus goes back to the font field")
check(call.name == "type_font_replace" and call.args.from == "Ghost" and call.args.to == "Inter" and call.args.did == "d1", "Replace asks the service")
check(toasts[#toasts].t == "Replaced Ghost with Inter" and #Panel.info:peek().missing == 0, "replaced: toast and fresh state")
Fake.answers.type_font_replace = function()
	error("document is read only")
end
Panel.info:set(overview())
gtree = Fake.render(Panel.rows(gctx))
click(gtree, "type-font-inter")
check(toasts[#toasts].tone == "danger" and string.find(toasts[#toasts].b, "read only", 1, true), "a failed replace says why")

-- ── the font field and picker ──
local ftree = Fake.render(Panel.family(gctx))
check(Fake.find(ftree, "type-font-family") ~= nil and Fake.find(ftree, "type-picker") ~= nil, "font field opens the picker")
check(Fake.find(ftree, "type-font-brand") and Fake.find(ftree, "type-font-inter") and Fake.find(ftree, "type-font-georgia"), "every family listed")
check(Fake.find(ftree, "type-picker-filter-document") and Fake.find(ftree, "type-picker-manage"), "filters and Manage custom fonts")
click(ftree, "type-font-inter")
check(updates[#updates].p.fontFamily == "Inter" and updates[#updates].label == "Font", "picking a family sets it")
click(ftree, "type-picker-manage")
check(Panel.dialog:peek() == true, "Manage opens the Custom fonts dialog")

-- ── the dialog ──
local closed = 0
local function dialog()
	return Fake.render(Dialog.Dialog { L = L, Kit = Kit, Look = Look, did = "d1", toast = gctx.toast, close = function()
		closed += 1
	end })
end
Panel.info:set(overview())
local dtree = dialog()
check(Fake.find(dtree, "type-fonts-dialog") and Fake.find(dtree, "type-fonts-family-brand") and Fake.find(dtree, "type-fonts-family-lab-font"), "document families listed")
check(Fake.find(dtree, "type-fonts-import") and Fake.find(dtree, "type-fonts-save") and Fake.find(dtree, "type-fonts-cancel"), "Import, Save, Cancel")
local dlg = Fake.find(dtree, "type-fonts-dialog")
check(type(dlg.props.on_file_drop) == "function" and type(dlg.props.on_key) == "function", "drop target and keys")
-- import two files, one bad
Fake.files = { { name = "New-Regular.ttf" }, { name = "bad.ttf" } }
Fake.answers.type_font_import = function(a)
	local f = a.files[1]
	if f.name == "bad.ttf" then
		return { entries = {}, errors = { { name = "bad.ttf", message = "This file is not a valid font" } } }
	end
	return { entries = { { family = "New", style = { url = "font:doc-2", key = "doc-2", weight = 400, italic = false, face = "New", license = "OFL" } } }, errors = {} }
end
click(dtree, "type-fonts-import")
check(Fake.opened[#Fake.opened].multiple == true and Fake.opened[#Fake.opened].filters ~= nil, "Import opens a font file chooser")
local imports = 0
for _, c in Fake.calls do
	if c.name == "type_font_import" then
		imports += 1
	end
end
check(imports == 2, "each file imported in turn")
-- dropped files that can't be read
dlg.props.on_file_drop({ { name = "dropped.ttf", unreadable = true } })
dtree = Fake.render(dlg)
local all = Fake.texts(dtree)
check(string.find(all, "bad.ttf", 1, true) and string.find(all, "not a valid font", 1, true), "a bad file's error shown")
-- save
Fake.answers.type_fonts_save = function(a)
	return overview({ saved = a.fonts, warnings = { "Lab Font: 1 style missing" } })
end
local save = Fake.find(dtree, "type-fonts-save")
save.props.on_click()
local sc = Fake.calls[#Fake.calls]
check(sc.name == "type_fonts_save" and sc.args.did == "d1", "Save sends the fonts")
local names = {}
for _, f in sc.args.fonts do
	names[f.name] = f
end
check(names.Brand and names["Lab Font"] and names.New, "saved: kept and imported families: " .. #sc.args.fonts)
check(names.New and names.New.styles[1].url == "font:doc-2", "imported style keeps its url")
check(closed == 1 and toasts[#toasts].b == "Lab Font: 1 style missing", "closes with the warning")
-- locate a missing file
Fake.files = { { name = "the file format.ttf" } }
Fake.answers.type_font_locate = function(a)
	local r = overview()
	r.document[2].styles[1].status = "ready"
	r.document[2].styles[1].key = "doc-3"
	r.located = a.url
	return r
end
Panel.info:set(overview())
dtree = dialog()
click(dtree, "type-fonts-family-lab-font")
dtree = Fake.render(Fake.find(dtree, "type-fonts-dialog"))
local loc = nil
for _, n in dtree do
	if n.props and type(n.props.id) == "string" and string.find(n.props.id, "^type%-fonts%-locate%-") then
		loc = n
	end
end
check(loc ~= nil, "a missing style offers Locate")
if loc then
	loc.props.on_click()
	local lc = Fake.calls[#Fake.calls]
	check(lc.name == "type_font_locate" and lc.args.url == "fonts/the file format.ttf" and lc.args.name == "the file format.ttf", "Locate sends the chosen file for that url")
end
-- Escape closes
local before = closed
local esc = Fake.find(dialog(), "type-fonts-dialog")
esc.props.on_key({ key = "Escape" })
check(closed == before + 1, "Escape closes the dialog")

-- ── palette rows and keys ──
local ops = {}
local ectx = {
	L = L, Kit = Kit, Look = Look,
	selection = function()
		return { "t1" }
	end,
	edit = function(o, label)
		table.insert(ops, { o = o, label = label })
	end,
	toast = gctx.toast,
	source = { did = "d1", selection = ui.use_state({}) },
}
Fake.render(Panel.rows(make_ctx(node)))
local acts = {}
Ext.actions(ectx, function(a)
	acts[a.label] = a
end)
check(acts["Text align justified"] and table.concat(acts["Text align justified"].keys, "+") == "Ctrl+Alt+J", "justify row with the format's key")
check(acts["Toggle italic"] and acts["Manage custom fonts…"] and acts["Select layers with missing fonts"], "style, fonts and missing rows")
check(acts["Toggle italic"].why() == nil, "enabled for selected text")
check(Ext.key(ectx, { key = "j", cmd = true, alt = true }) and ops[#ops].o[1].props.textAlign == "justify", "Ctrl+Alt+J justifies")
check(Ext.key(ectx, { key = "t", cmd = true, alt = true }) and ops[#ops].o[1].props.textAlign == "center", "Ctrl+Alt+T centres")
node.underline = nil
check(Ext.key(ectx, { key = "u", cmd = true }) and ops[#ops].o[1].props.underline == true, "Ctrl+U underlines")
check(Ext.key(ectx, { key = "u", cmd = true }) and ops[#ops].o[1].props.underline == "__null", "Ctrl+U again removes it")
check(not Ext.key(ectx, { key = "i", cmd = true, editing = true }), "keys left to the text editor while typing")
-- (061) every typography shortcut leaves inline editing alone: no edit, no claim of the key
local before = #ops
local all_free = true
for _, k in { { key = "i", cmd = true }, { key = "u", cmd = true }, { key = "x", cmd = true, shift = true }, { key = "l", cmd = true, alt = true },
	{ key = "t", cmd = true, alt = true }, { key = "r", cmd = true, alt = true }, { key = "j", cmd = true, alt = true } } do
	k.editing = true
	all_free = all_free and not Ext.key(ectx, k)
end
check(all_free and #ops == before, "Ctrl+I/U, Ctrl+Shift+X and Ctrl+Alt+L/T/R/J are the text editor's while typing (no edit made)")
check(Ext.key(ectx, { key = "x", cmd = true, shift = true }) and #ops == before + 1, "control: the same Ctrl+Shift+X acts once editing ends")
check(not Ext.key(ectx, { key = "x", cmd = true }), "Ctrl+X stays Cut")
acts["Select layers with missing fonts"].run()
check(ectx.source.selection:peek()[1] == "t2" and string.find(toasts[#toasts].t, "Ghost", 1, true), "missing-font layers selected")
Panel.dialog:set(false)
check(Ext.inspector(ectx, {}) == nil, "no dialog mounted when closed")
Panel.dialog:set(true)
check(Ext.inspector(ectx, {}) ~= nil, "the dialog mounts in the inspector")
local other = { L = L, Kit = Kit, Look = Look, selection = function()
	return { "zz" }
end, edit = ectx.edit, toast = gctx.toast, source = ectx.source }
check(not Ext.key(other, { key = "i", cmd = true }) and acts["Toggle italic"].why ~= nil, "nothing for a non-text selection")

print(if failures == 0 then "type_ui: all passed" else `type_ui: {failures} failed`)
if failures > 0 then
	error("failures")
end
