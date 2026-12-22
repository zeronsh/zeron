--!nonstrict
-- Audit 059 on Lab's side, offline: Flex layout's "Include stroke in layout"
-- control (tab/shape_props_p08) drives real edits through the engine's ops,
-- one commit and one undo step each (Designs over lane 01's review_support
-- fake database, the way the service's `edit` call commits), then undo, redo,
-- unrelated edits, Remove flex layout, and the file format write and reopen. Run at the
-- plugin root by tests/p08_acceptance.py, with review_support.luau beside it.
-- the format's side (no the file format app): reports/08-acceptance.md.

local S = require("./review_support")
local Designs = require("./engine/designs")
local Edit = require("./engine/edit")
local Ops = require("./engine/ops")
local DesignFile = require("./engine/design_file")
local Text = require("./engine/text")
local Props = require("./tab/shape_props_p08")
Text.use(function(s, o)
	return #s * o.size * 0.5, o.size * 1.25
end)

S.Designs = Designs
Designs.init(S.zeron)
S.use("p08-059")

local results = {}
local function check(what: string, ok: any, got: any?)
	table.insert(results, { what = what, ok = ok and true or false, got = got })
end

-- The service's `edit`: one draft, the ops, one commit (one undo step).
local function edit(d: any, ops: { any }, label: string)
	local draft = Edit.draft(d)
	draft.person = true
	local okr, made = pcall(Ops.run, draft, ops)
	if not okr then
		Designs.rollback(d)
		error(if type(made) == "table" and made.draft_error then made.draft_error else tostring(made), 0)
	end
	draft:finish()
	return Designs.commit(d, label, "person", nil)
end

local function node(d: any, id: string): any
	local f = Edit.draft(d):find(id)
	return f and f.node
end
local function boxes(d: any): { [string]: any }
	local out = {}
	local function walk(n)
		out[n.id] = n.__box
		for _, c in n.children or {} do
			walk(c)
		end
	end
	for _, r in Edit.draft(d):laid_out(nil) do
		walk(r)
	end
	return out
end
local function gap_after_s1(d: any): number
	local b = boxes(d)
	return b.s2.x - b.s1.x
end
local function on(d: any): boolean
	return node(d, "row").layoutIncludeStroke == true
end

-- The Properties control on the selected frame; its edits go through edit().
local function control(d: any): any
	local sel = { { id = "row", node = node(d, "row") } }
	local h = {
		check = function(label, get, set)
			return { label = label, get = get, set = set }
		end,
		shared = function(f)
			return f(sel[1])
		end,
		update = function(props, label)
			edit(d, { { op = "update", id = "row", props = props } }, label)
		end,
	}
	return Props.include_stroke(h)
end

local d = Designs.create("Stroke 059", { version = "1.0", children = {
	{ id = "row", type = "frame", name = "Row", x = 0, y = 0, layout = "horizontal", gap = 0, children = {
		{ id = "s1", type = "rectangle", name = "S1", width = 20, height = 20, stroke = { fill = "#000000", thickness = 4, align = "outside" } },
		{ id = "s2", type = "rectangle", name = "S2", width = 20, height = 20 },
	} },
	{ id = "other", type = "rectangle", name = "Other", x = 200, y = 0, width = 30, height = 30, fill = "#FF0000" },
} })

-- control and edit
local c = control(d)
check("control: label and off at first", c.label == "Include stroke in layout" and c.get() == false)
check("off: strokes take no room (S2 at +20)", gap_after_s1(d) == 20, gap_after_s1(d))
c.set(true)
check("control on: the frame has layoutIncludeStroke", on(d))
check("control reads it back", control(d).get() == true)
check("on: S2 at +24", gap_after_s1(d) == 24, gap_after_s1(d))
local can_undo = Designs.can(d)
check("one undo step made", can_undo == true)

-- undo / redo
local u = Designs.undo(d)
check("undo: label is the control's", u ~= nil and u.label == "Include stroke in layout", u and u.label)
check("undo: off again, S2 at +20", not on(d) and gap_after_s1(d) == 20, gap_after_s1(d))
local r = Designs.redo(d)
check("redo: on again, S2 at +24", r ~= nil and on(d) and gap_after_s1(d) == 24, gap_after_s1(d))

-- unrelated edits keep it (each its own commit)
local unrelated = {
	{ "rename the frame", { { op = "update", id = "row", props = { name = "Row 2" } } } },
	{ "recolor a child", { { op = "update", id = "s2", props = { fill = "#00FF00" } } } },
	{ "move another layer", { { op = "update", id = "other", props = { x = 260 } } } },
	{ "change the gap", { { op = "update", id = "row", props = { gap = 8 } } } },
	{ "turn the flow vertical", { { op = "update", id = "row", props = { layout = "vertical" } } } },
	{ "add a child", { { op = "insert", parent = "row", node = { id = "s3", type = "rectangle", name = "S3", width = 10, height = 10 } } } },
}
local kept = true
for _, e in unrelated do
	local okc, err = pcall(edit, d, e[2], e[1])
	local still = okc and on(d)
	check("kept after: " .. e[1], still, if okc then nil else err)
	kept = kept and still
end
local b = boxes(d)
check("vertical with gap 8: S2 starts 4 + 20 + 4 + 8 after S1's top", b.s2.y - b.s1.y == 32, b.s2.y - b.s1.y)
for _ = 1, #unrelated do
	Designs.undo(d)
end
check("undoing the unrelated edits leaves it on, S2 at +24", on(d) and gap_after_s1(d) == 24, gap_after_s1(d))
for _ = 1, #unrelated do
	Designs.redo(d)
end
check("redoing them leaves it on", on(d) and node(d, "row").layout == "vertical")

-- the file format write and reopen, after the edits
local file_fields = DesignFile.toDesignFile(d.doc)
local function design_file_row(doc: any): any
	local function find(list)
		for _, n in list or {} do
			if n.id == "row" then
				return n
			end
			local f = find(n.children)
			if f then
				return f
			end
		end
		return nil
	end
	return find(doc and doc.children)
end
local pr = design_file_row(file_fields)
check("design file: layoutIncludeStroke is a boolean true on the frame", pr ~= nil and pr.layoutIncludeStroke == true, pr and tostring(pr.layoutIncludeStroke))
check("design file: no includeStroke key", pr ~= nil and pr.includeStroke == nil)
local back = DesignFile.fromDesignFile(file_fields)
local br = design_file_row(back)
check("reopened: kept", br ~= nil and br.layoutIncludeStroke == true)
local again = design_file_row(DesignFile.fromDesignFile(DesignFile.toDesignFile(back)))
check("second trip: kept", again ~= nil and again.layoutIncludeStroke == true)

-- the control off clears it (the reference editor writes false by leaving it out)
control(d).set(false)
check("control off: cleared, not false", node(d, "row").layoutIncludeStroke == nil)
local off_row = design_file_row(DesignFile.toDesignFile(d.doc))
check("design file with it off: key left out (as the reference editor writes)", off_row ~= nil and off_row.layoutIncludeStroke == nil)
Designs.undo(d)
check("undo the off: on again", on(d))

-- Remove flex layout drops it (the format's serializer drops it with layout none)
local okx, errx = pcall(edit, d, { { op = "unlayout", ids = { "row" } } }, "Remove flex layout")
check("Remove flex layout: cleared with the layout", okx and node(d, "row").layoutIncludeStroke == nil and (node(d, "row").layout == nil or node(d, "row").layout == "none"), errx)
Designs.undo(d)
check("undo Remove flex layout: back on", on(d) and node(d, "row").layout == "vertical")

-- a design file that has it with no flex layout opens without error, keeps it
local odd = DesignFile.fromDesignFile({ version = "2.18", children = { { id = "z", type = "frame", x = 0, y = 0, width = 10, height = 10, layout = "none", layoutIncludeStroke = true } } })
check("design file with it on a non-flex frame opens", odd ~= nil and odd.children ~= nil and #odd.children == 1)

local failed = 0
for _, x in results do
	if not x.ok then
		failed += 1
		print("FAIL 059 " .. x.what .. (if x.got ~= nil then ": " .. tostring(x.got) else ""))
	end
end
print(string.format("059-lab %d/%d", #results - failed, #results))
if failed > 0 then
	error(failed .. " failed")
end
