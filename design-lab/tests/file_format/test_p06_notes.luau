--!nonstrict
-- Lane 06 (audit 053, 054): sticky notes and layer metadata through the file format
-- converter after parity/p06_editor_controls.py. A file note opens as a Lab
-- note (note = true); a note made in the Lab writes back as a file note with
-- its colour and words; metadata survives import, a duplicate's deep copy
-- and export, and removing it in the Lab removes it from a re-exported
-- placeholder while keeping Vu's private part.
local L = require("./lib")
local DesignFile, J = L.DesignFile, L.J
local check = L.check

if not string.find(tostring(DesignFile.toDesignFile), "function", 1, true) then
	error("engine/design_file did not load")
end

local function find(l: any, id: string): any
	local hit = nil
	L.walk(l, function(n)
		if n.id == id and hit == nil then
			hit = n
		end
	end)
	return hit
end
local function pfind(doc: any, id: string): any
	local hit = nil
	local function go(l)
		for _, n in l or {} do
			if n.id == id then
				hit = n
			end
			go(n.children)
		end
	end
	go(doc.children)
	return hit
end

local DOC = J.decode([==[
{
  "version": "2.26",
  "children": [
    { "type": "frame", "id": "page", "name": "Page", "x": 0, "y": 0, "width": 800, "height": 600, "layout": "none", "children": [
      { "type": "text", "id": "hero", "content": "Hello", "x": 10, "y": 10,
        "metadata": { "type": "dom-import", "sourceUrl": "https://example.com/a/page.html", "tag": "h1", "htmlId": "top", "href": "../b", "dataTestid": "hero" } },
      { "type": "rectangle", "id": "photo", "x": 10, "y": 100, "width": 100, "height": 80, "fill": "#cccccc",
        "metadata": { "type": "unsplash", "author": "Ada", "link": "https://unsplash.com/photos/x" } }
    ] },
    { "type": "note", "id": "memo", "x": 900, "y": 0, "width": 200, "height": 120, "content": "Check spacing", "color": "#AEDEFF",
      "metadata": { "type": "dom-import", "sourceUrl": "https://example.com/" } },
    { "type": "note", "id": "plain", "x": 900, "y": 200, "width": 200, "height": 120, "content": "Yellow" }
  ]
}
]==])

local d, warnings = DesignFile.fromDesignFile(L.stored(DOC))
check(d ~= nil, "imported: " .. tostring(warnings and warnings[1]))

-- notes are notes
local memo, plain = find(d.children, "memo"), find(d.children, "plain")
check(memo.type == "frame" and memo.note == true and memo.fill == "#AEDEFF", "the file format note opens as a Lab note with its colour")
check(plain.note == true and plain.fill == "#FEE484", "a note without colour is yellow")
check(memo.metadata and memo.metadata.sourceUrl == "https://example.com/", "a note keeps its metadata")

-- metadata on ordinary layers
local hero, photo = find(d.children, "hero"), find(d.children, "photo")
check(hero.metadata and hero.metadata.tag == "h1" and hero.metadata.dataTestid == "hero", "dom-import metadata kept on import")
check(photo.metadata and photo.metadata.type == "unsplash" and photo.metadata.author == "Ada", "photo credit kept on import")

-- a duplicate (ops.luau deep-copies the stored node) keeps it
local dup = L.stored(hero)
check(dup.metadata.sourceUrl == hero.metadata.sourceUrl and dup.metadata ~= hero.metadata, "a duplicate carries its own copy")

-- edits in the Lab: recolour and reword the imported note, remove one
-- layer's metadata, change another's, add a Lab note
memo.fill = "#B3EBBD"
for _, c in memo.children do
	if c.type == "text" then
		c.content = "Spacing checked"
	end
end
memo.metadata = nil
photo.metadata = { type = "unsplash", author = "Grace", link = "https://unsplash.com/photos/y" }
table.insert(d.children, {
	id = "fresh", type = "frame", name = "Note", note = true, x = 1200, y = 0, width = 250, height = 219,
	fill = "#FFBEB2", cornerRadius = 4, layout = "vertical", padding = 12, clip = true,
	metadata = { type = "dom-import", sourceUrl = "https://example.org/x" },
	children = { { id = "fresh-t", type = "text", name = "content", content = "Ship the gallery list view", fill = "#1F2937", fontSize = 14 } },
})
table.insert(d.children, {
	id = "blank", type = "frame", name = "Note", note = true, x = 1500, y = 0, width = 250, height = 219,
	fill = "#FEE484", layout = "vertical", padding = 12,
	children = { { id = "blank-t", type = "text", name = "content", content = "", fill = "#1F2937", fontSize = 14 } },
})

local out, ow = DesignFile.toDesignFile(L.stored(d))
check(out ~= nil, "exported: " .. tostring(ow and ow[1]))

local pm = pfind(out, "memo")
check(pm and pm.type == "note" and pm.color == "#B3EBBD" and pm.content == "Spacing checked", "imported note: colour and words written back")
check(pm and pm.metadata == nil, "metadata removed in the Lab is gone from the file format note")
local pp = pfind(out, "plain")
check(pp and pp.type == "note" and pp.content == "Yellow" and pp.color == nil, "untouched note unchanged")

local pf = pfind(out, "fresh")
check(pf and pf.type == "note", "a Lab note exports as a file note")
check(pf and pf.color == "#FFBEB2" and pf.content == "Ship the gallery list view", "with its colour and words")
check(pf and pf.width == 250 and pf.height == 219 and pf.x == 1200, "and its box")
check(pf and pf.children == nil and pf.note == nil and pf.fill == nil, "no frame keys leak into the note")
check(pf and pf.metadata and pf.metadata.sourceUrl == "https://example.org/x" and pf.metadata.vu == nil, "its metadata exported as is")
local pb = pfind(out, "blank")
check(pb and pb.type == "note" and pb.content == nil and pb.color == nil, "an empty yellow note writes no content or colour")

local ph = pfind(out, "hero")
check(ph and ph.metadata and ph.metadata.tag == "h1" and ph.metadata.htmlId == "top" and ph.metadata.vu == nil, "metadata delivered unchanged on export")
local pph = pfind(out, "photo")
check(pph and pph.metadata and pph.metadata.author == "Grace", "edited photo credit exported")

-- and back again: the Lab note is a note after a second import
local again = DesignFile.fromDesignFile(L.stored(out))
local f2 = find(again.children, "fresh")
check(f2 and f2.note == true and f2.fill == "#FFBEB2", "round trip keeps the Lab note a note")
local t2 = nil
for _, c in (f2 and f2.children) or {} do
	if c.type == "text" then
		t2 = c.content
	end
end
check(t2 == "Ship the gallery list view", "and its words")

-- a placeholder that had Vu-private metadata keeps that part when the
-- visible metadata is removed
local VU = J.decode([==[
{ "version": "2.26", "children": [
  { "type": "note", "id": "keepvu", "x": 0, "y": 0, "width": 100, "height": 100, "content": "x",
    "metadata": { "type": "dom-import", "sourceUrl": "https://a.example/", "vu": { "locked": true } } }
] }
]==])
local dv = DesignFile.fromDesignFile(L.stored(VU))
local kv = find(dv.children, "keepvu")
kv.metadata = nil
local ov = DesignFile.toDesignFile(L.stored(dv))
local pkv = pfind(ov, "keepvu")
check(pkv and (pkv.metadata == nil or pkv.metadata.sourceUrl == nil), "visible metadata removed")
check(pkv and pkv.metadata and pkv.metadata.vu and pkv.metadata.vu.locked == true, "Vu's private part kept")

L.done("test_p06_notes")
