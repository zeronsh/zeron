--!nonstrict
-- Lane 06 (audit 054): layer metadata from a fixture (tests/fixtures/
-- p06_metadata.luau) through the file format converter after parity/
-- p06_editor_controls.py. Import keeps every key as the reference editor wrote it, a
-- duplicate gets its own copy, export writes it back unchanged, and a
-- second import is identical. tests/p06_ext_test.luau shows the same
-- fixture in the inspector's Metadata section.
local L = require("./lib")
local DesignFile, J = L.DesignFile, L.J
local check = L.check
local FIXTURE = require("../fixtures/p06_metadata")

local function find(l: any, id: string): any
	local hit = nil
	L.walk(l, function(n)
		if n.id == id and hit == nil then
			hit = n
		end
	end)
	return hit
end

local function same(a: any, b: any): boolean
	return #L.diff(a, b, 1) == 0
end

local doc = J.decode(FIXTURE)
local want: { [string]: any } = {}
L.walk(doc.children, function(n)
	if n.metadata then
		want[n.id] = n.metadata
	end
end)
check(want.hero and want.trap and want.photo and want.memo, "the fixture has its four layers with metadata")

local d, warnings = DesignFile.fromDesignFile(L.stored(doc))
check(d ~= nil, "imported: " .. tostring(warnings and warnings[1]))

for id, md in want do
	local n = find(d.children, id)
	check(n ~= nil and same(n.metadata, md), `{id}: metadata kept as written on import`)
end
check(find(d.children, "bare").metadata == nil, "a layer without metadata gets none")
local memo = find(d.children, "memo")
check(memo.note == true and memo.fill == "#C7F0C4", "the note opens as a note with its own colour")

-- a duplicate (the stored node deep-copied) carries its own copy
local hero = find(d.children, "hero")
local dup = L.stored(hero)
check(same(dup.metadata, hero.metadata) and dup.metadata ~= hero.metadata, "a duplicate's metadata is its own copy")

-- export writes each one back as it came
local out, ow = DesignFile.toDesignFile(L.stored(d))
check(out ~= nil, "exported: " .. tostring(ow and ow[1]))
local function pfind(id: string): any
	local hit = nil
	local function go(l)
		for _, n in l or {} do
			if n.id == id and hit == nil then
				hit = n
			end
			go(n.children)
		end
	end
	go(out.children)
	return hit
end
for id, md in want do
	local n = pfind(id)
	local got = n and n.metadata
	if got and got.vu then
		got = table.clone(got)
		got.vu = nil
	end
	check(got ~= nil and same(got, md), `{id}: metadata exported unchanged`)
end

-- and a second import is the same again
local again = DesignFile.fromDesignFile(L.stored(out))
for id, md in want do
	local n = find(again.children, id)
	check(n ~= nil and same(n.metadata, md), `{id}: unchanged after a round trip`)
end

L.done("test_p06_metadata")
