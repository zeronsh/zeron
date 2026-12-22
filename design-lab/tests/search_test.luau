-- Tests for engine/search.luau. Run through `python3 design-lab/search_index.py
-- --selftest`, which builds a fixture asset tree, writes reference_index.luau
-- and fixture_catalog.luau into a scratch plugin/engine folder, and runs this
-- file there with the Luau CLI.
local Search = require("./search")
local catalog = require("./fixture_catalog")

local passed, failed = 0, 0
local function test(name, fn)
	local ok, err = pcall(fn)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end

local function ids(rows)
	local out = {}
	for i, r in rows do out[i] = r.id end
	return out
end

local function has(rows, id)
	for _, r in rows do
		if r.id == id then return true end
	end
	return false
end

local function position(rows, id)
	for i, r in rows do
		if r.id == id then return i end
	end
	return nil
end

local function eqList(a, b)
	assert(#a == #b, "length " .. #a .. " ~= " .. #b .. ": " .. table.concat(a, ", "))
	for i = 1, #a do assert(a[i] == b[i], i .. ": " .. tostring(a[i]) .. " ~= " .. tostring(b[i])) end
end

test("empty query keeps original order", function()
	eqList(ids(Search.find(catalog, "")), ids(catalog))
	eqList(ids(Search.find(catalog, "   ")), ids(catalog))
	eqList(ids(Search.find(catalog, nil)), ids(catalog))
end)

test("empty query with kind filters in order", function()
	local want = {}
	for _, r in catalog do
		if r.kind == "guide" then table.insert(want, r.id) end
	end
	eqList(ids(Search.find(catalog, "", "guide")), want)
end)

test("returns the original rows", function()
	local rows = Search.find(catalog, "halftone")
	assert(#rows == 1 and rawequal(rows[1], catalog[2]), "expected the halftone row itself")
end)

test("exact title ranks first", function()
	local rows = Search.find(catalog, "Typography")
	assert(rows[1].id == "guide/typography", "first is " .. rows[1].id)
end)

test("exact id ranks first", function()
	assert(Search.find(catalog, "kit/halo-lib")[1].id == "kit/halo-lib")
	assert(Search.find(catalog, "better-accessibility")[1].id == "guide/better-accessibility")
end)

test("typography across guides and styles", function()
	local rows = Search.find(catalog, "typography")
	for _, id in { "guide/better-typography", "guide/pencil-skills-better-typography-choosing-fonts",
		"guide/out-skills-pen-dev-guide-charts", "style/brutalist-console", "look/brutalist-console-hero" } do
		assert(has(rows, id), "missing " .. id)
	end
	assert(not has(rows, "kit/halo-lib"), "kit bodies are not indexed")
	assert(not has(rows, "style/soft-bento"), "soft bento does not mention typography")
	assert(position(rows, "guide/better-typography") < position(rows, "guide/out-skills-pen-dev-guide-charts"),
		"title match should outrank a passing mention")
end)

test("accessibility across guides", function()
	local rows = Search.find(catalog, "accessibility")
	assert(has(rows, "guide/better-accessibility"))
	assert(has(rows, "guide/pencil-skills-better-colors-accessibility-contrast"))
	assert(not has(rows, "guide/typography"))
	assert(not has(rows, "kit/halo-lib"))
end)

test("no false positives", function()
	eqList(ids(Search.find(catalog, "zz-no-such-thing-9f3c1e7a")), {})
	eqList(ids(Search.find(catalog, "9f3c1e7a")), {})
	eqList(ids(Search.find(catalog, "zz")), {})
end)

test("every word must match", function()
	eqList(ids(Search.find(catalog, "bento grid")), { "style/soft-bento" })
	eqList(ids(Search.find(catalog, "bento typography")), {})
end)

test("stop words are ignored", function()
	eqList(ids(Search.find(catalog, "the bento")), { "style/soft-bento" })
end)

test("prefix matches", function()
	local rows = Search.find(catalog, "typo")
	assert(has(rows, "guide/better-typography") and has(rows, "style/brutalist-console"))
	assert(has(Search.find(catalog, "accessib"), "guide/better-accessibility"))
	assert(has(Search.find(catalog, "keyb"), "guide/better-accessibility"), "prefix into text")
end)

test("kind filter", function()
	eqList(ids(Search.find(catalog, "typography", "style")), { "style/brutalist-console" })
	eqList(ids(Search.find(catalog, "typography", "shader")), {})
end)

test("shared source ranks in catalog order", function()
	eqList(ids(Search.find(catalog, "brutalist")), { "style/brutalist-console", "look/brutalist-console-hero" })
end)

test("file names match", function()
	assert(has(Search.find(catalog, "choosing"), "guide/pencil-skills-better-typography-choosing-fonts"))
end)

test("text-only hit: kerning", function()
	local want = "guide/pencil-skills-better-typography-spacing-and-sizing"
	for _, kind in { "guide", nil :: string? } do
		local rows = Search.find(catalog, "kerning", kind)
		eqList(ids(rows), { want })
	end
	local row = Search.find(catalog, "kerning")[1]
	local visible = string.lower(row.id .. " " .. row.title .. " " .. row.path)
	assert(not string.find(visible, "kern", 1, true), "kerning must come from the indexed text")
	eqList(ids(Search.find(catalog, "kern", "guide")), { want })
end)

test("license and attribution rank below reference pages", function()
	local rows = Search.find(catalog, "typography", "guide")
	local last = 0
	for i, r in rows do
		if not string.find(r.path, "LICENSE", 1, true) and not string.find(r.path, "ATTRIBUTION", 1, true) then
			last = i
		end
	end
	for _, id in { "guide/pencil-skills-better-typography-attribution", "guide/pencil-skills-better-typography-license" } do
		local p = position(rows, id)
		assert(p and p > last, id .. " ranks above a reference page: " .. table.concat(ids(rows), ", "))
	end
end)

test("license and attribution still win on exact search", function()
	assert(Search.find(catalog, "Attribution")[1].id == "guide/pencil-skills-better-typography-attribution")
	assert(Search.find(catalog, "License", "guide")[1].id == "guide/pencil-skills-better-typography-license")
	assert(Search.find(catalog, "pencil-skills-better-typography-license")[1].id
		== "guide/pencil-skills-better-typography-license")
end)

test("punctuation only matches nothing", function()
	eqList(ids(Search.find(catalog, "!!!")), {})
end)

print(string.format("search: %d passed, %d failed", passed, failed))
if failed > 0 then error("search tests failed") end
