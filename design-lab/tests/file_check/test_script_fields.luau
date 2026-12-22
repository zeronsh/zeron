--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../../engine/saved_names") end, function() return require("../../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- Script node fields through a file round trip (audit 151, lane 16's script
-- nodes): `name` and `cornerRadius` must leave as the file had them or as
-- the person set them, never as the importer's drawn-card defaults
-- (name = the type, cornerRadius = 8). Absent and explicit-default values
-- look the same in the drawn node, so only provenance can tell them apart:
-- a fix that compares values alone fails the "edited to the default" cases.
-- Each case runs held (as imported) and released (code_node.release, what
-- Run does before drawing), and the edited export is reopened once.
-- Skipped when the plugin has no lane 16 (engine/code_node).
local okc, CodeNode = pcall(function() return require("./engine/code_node") end)
if not okc then
	print("script fields: skipped, no engine/code_node (lane 16): " .. tostring(CodeNode))
	return
end
local Designs = require("./engine/designs")
local Images = require("./engine/images")
local Project = require("./engine/design_project")
local Fid = require("./engine/design_file_fidelity")
local Text = require("./engine/text")
local J = require("./engine/json")
local z = { json = { encode = J.encode, decode = J.decode } }
Text.use(function(s: string, o: any)
	return #s * o.size * 0.55, o.line_height
end)

local passed, failed = 0, 0
local fails = {}
local function check(ok: any, what: string)
	if ok then
		passed += 1
	else
		failed += 1
		table.insert(fails, what)
		print("FAIL " .. what)
	end
end
local function bind(d: any)
	return Images.links(d.did)
end
local function shader(name: string)
	return "still:" .. name
end

local NONE = "<absent>"
local function show(v: any): string
	if v == nil then
		return NONE
	end
	return if type(v) == "string" then `"{v}"` else tostring(v)
end

-- id, the file's fields, the person's edit (NONE removes), the file format fields expected after export
local CASES = {
	{ id = "abs", src = {}, edit = nil, want = {} },
	{ id = "def", src = { name = "script", cornerRadius = 8 }, edit = nil, want = { name = "script", cornerRadius = 8 } },
	{ id = "non", src = { name = "Chart", cornerRadius = 4 }, edit = nil, want = { name = "Chart", cornerRadius = 4 } },
	{ id = "to_def", src = { name = "Chart", cornerRadius = 4 }, edit = { name = "script", cornerRadius = 8 }, want = { name = "script", cornerRadius = 8 } },
	{ id = "abs_to_def", src = {}, edit = { name = "script", cornerRadius = 8 }, want = { name = "script", cornerRadius = 8 } },
	{ id = "abs_to_non", src = {}, edit = { name = "Plot", cornerRadius = 12 }, want = { name = "Plot", cornerRadius = 12 } },
	{ id = "removed", src = { name = "Chart", cornerRadius = 4 }, edit = { name = NONE, cornerRadius = NONE }, want = {} },
	{ id = "def_removed", src = { name = "script", cornerRadius = 8 }, edit = { name = NONE, cornerRadius = NONE }, want = {} },
}
local FIELDS = { "name", "cornerRadius" }

local children = { { type = "frame", id = "card", x = 0, y = 0, width = 40, height = 40, fill = "#EEEEEE" } }
for i, c in CASES do
	local n = { type = "script", id = c.id, scriptUri = "scripts/plot.js", x = i * 120, y = 0, width = 100, height = 80 }
	for k, v in c.src do
		n[k] = v
	end
	table.insert(children, n)
end
local source = { version = "2.6", children = children }
local text0 = J.encode(source)
local assets = { { url = "scripts/plot.js", data = "// @schema {}\nexport default function () { return [] }" } }

local function index(list_: any, by: any)
	for _, n in (if type(list_) == "table" then list_ else {}) do
		if type(n) == "table" then
			if type(n.id) == "string" then
				by[n.id] = n
			end
			index(n.children, by)
		end
	end
	return by
end

local function open(text: string, name: string): any
	local r = Project.import(z, { format = SavedNames.KEY, text = text, name = name, assets = assets }, J.decode(text), shader, bind)
	return Designs.get(r.did)
end

local function export(d: any): any
	d.version = (d.version or 0) + 1
	local r = Project.export(z, d, false, nil)
	return r, J.decode(r.text)
end

-- state: "held" or "released"; edited: apply each case's edit
local function run(state: string, edited: boolean): (any, any)
	local d = open(text0, `Script fields {state}`)
	local by = index(d.doc.children, {})
	if state == "released" then
		for _, c in CASES do
			local n = by[c.id]
			check(n and CodeNode.release(n), `{state} {c.id}: release a held imported node`)
		end
	else
		for _, c in CASES do
			local n = by[c.id]
			check(n and type(n.code) == "table" and n.code.held == true, `{state} {c.id}: an imported node is held`)
		end
	end
	by.card.x = 5 -- an unrelated edit forces the rebuild path
	if edited then
		for _, c in CASES do
			for k, v in c.edit or {} do
				by[c.id][k] = if v == NONE then nil else v
			end
		end
	end
	local r, out = export(d)
	local file_fields = index(out.children, {})
	for _, c in CASES do
		local want = if edited then c.want else c.src
		local got = file_fields[c.id]
		check(got and got.type == "script", `{state} {c.id}: exported as a file script node`)
		for _, k in FIELDS do
			local g = got and got[k]
			check(g == want[k], `{state}{if edited then " edited" else ""} {c.id}.{k}: file {show(c.src[k])}, want {show(want[k])}, got {show(g)}`)
		end
	end
	if not edited then
		-- nothing but the card changed: the loss report agrees
		local ids = {}
		for _, ch in Fid.semantic(source, out).changed do
			table.insert(ids, `{ch.id}:{table.concat(ch.keys, ",")}`)
		end
		check(r.check.report.changed == 1 and #ids == 1 and ids[1] == "card:x",
			`{state} unedited: only the card changed (report {r.check.report.changed}: {table.concat(ids, "; ")})`)
	end
	return r, out
end

run("held", false)
local edited_held = run("held", true)
run("released", false)
run("released", true)

-- reopen the edited export: a second rebuild keeps every field as the first wrote it
do
	local first = J.decode(edited_held.text)
	local d = open(edited_held.text, "Script fields reopened")
	index(d.doc.children, {}).card.x = 9
	local _, out = export(d)
	local a, b = index(first.children, {}), index(out.children, {})
	for _, c in CASES do
		for _, k in FIELDS do
			check(a[c.id] and b[c.id] and a[c.id][k] == b[c.id][k],
				`reopened {c.id}.{k}: first export {show(a[c.id] and a[c.id][k])}, second {show(b[c.id] and b[c.id][k])}`)
		end
	end
end

print(`script fields: {passed} passed, {failed} failed`)
if failed > 0 then
	error("failures", 0)
end
