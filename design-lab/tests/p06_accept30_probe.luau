--!nonstrict
-- Lane 06 for lane 30 (audit 053, 054): lane 30's probe shapes beside the
-- shapes version 2.0.2 and the Lab use, through the same edit path an insert
-- takes (engine/edit draft + engine/ops). Run from an assembled design-lab
-- root (tests/p06_accept30.py stages one and runs this in it). Synthetic.
local Edit = require("./engine/edit")
local Ops = require("./engine/ops")

local checks, failures = 0, 0
local function check(ok, what)
	checks += 1
	if not ok then
		failures += 1
		print("FAIL " .. what)
	end
end
local function draft()
	return Edit.draft({ did = "d1", name = "T", version = 1, doc = { version = "1.0", children = {} } })
end
local function warned(dr, key)
	for _, w in dr.warnings do
		if w.property == key or string.find(tostring(w.message), `"{key}"`, 1, true) then
			return true
		end
	end
	return false
end

-- 053: a sticky note is the format's { type = "note" } in a design file file and a frame
-- with note = true in the Lab (the file format import maps one to the other: tests/file_format/
-- test_p06_notes.luau)
local lab_note = { type = "frame", name = "Sticky", note = true, width = 250, height = 219, fill = "#C7F0C4",
	children = { { type = "text", name = "content", content = "Fix spacing" } } }
local dr = draft()
local made = Ops.run(dr, { { op = "insert", node = lab_note } })
local n = made[1] and dr:find(made[1])
check(n ~= nil and n.node.note == true and #dr.warnings == 0, "053 Lab shape: a frame with note = true inserts with no warning")
local ok_probe = pcall(function()
	local d2 = draft()
	Ops.run(d2, { { op = "insert", node = { type = "note", name = "Sticky", content = "Fix spacing", color = "yellow", width = 200, height = 200 } } })
	local m = d2.doc and d2.doc.children and d2.doc.children[1]
	assert(m and m.type == "note")
end)
print(`053 lane 30 probe shape (type = "note", color = "yellow") through the Lab's insert: {if ok_probe then "accepted" else "refused (no Lab node type note; the format's note maps to a frame on import)"}`)

-- 054: the reference editor keeps a layer's source, tag and image credit in `metadata`
-- (dom-import: sourceUrl, tag, htmlId, href, data*; unsplash: author, link).
-- "Layer context" is the layer's context menu, not a node property.
local dr3 = draft()
Ops.run(dr3, { { op = "insert", node = { type = "frame", name = "Hero", width = 10, height = 10,
	metadata = { type = "dom-import", sourceUrl = "https://example.com/start", tag = "h1", htmlId = "top" } } },
	{ op = "insert", node = { type = "rectangle", name = "Photo", width = 10, height = 10,
		metadata = { type = "unsplash", author = "Ada Example", link = "https://unsplash.com/photos/abc" } } } })
check(#dr3.warnings == 0, "054 file-shaped metadata (source link, tag, unsplash credit) inserts with no warning")
local dr4 = draft()
Ops.run(dr4, { { op = "insert", node = { type = "frame", name = "Hero", width = 10, height = 10, context = "hero section",
	metadata = { owner = "design" }, credit = "Photo by A" } } })
print(`054 lane 30 probe shape: flat context/credit keys warned as unknown: context {warned(dr4, "context")}, credit {warned(dr4, "credit")}; metadata.owner kept with no warning: {not warned(dr4, "metadata")}`)
check(not warned(dr4, "metadata"), "054 any metadata object is kept without a warning")

print(`p06_accept30_probe: {checks - failures}/{checks} checks`)
if failures > 0 then
	error("failures", 0)
end
