--!nonstrict
-- engine/svg_target.luau: agent SVG into an existing Frame. Run from anywhere:
--   luau design-lab/tests/svg_target_test.luau
-- Uses the module's own svg.luau and the generated plugin's Edit (needs
-- design-lab/build/design-lab); Designs is a stand-in that counts commits
-- and rolls back to the last one.

local Put = require("../overlay/engine/svg_target")
local Svg = require("../overlay/engine/svg")
local Edit = require("../build/design-lab/engine/edit")
-- text measured as svg_test.luau does: an average advance a character
require("../build/design-lab/engine/text").use(function(s: string, o: any)
	return #s * o.size * 0.56, o.line_height or o.size * 1.2
end)

local passed, failed = 0, 0
local function test(name: string, fn: () -> ())
	local ok, err = pcall(fn)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function eq(a: any, b: any, what: string?)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end
local function near(a: any, b: number, what: string?)
	if type(a) ~= "number" or math.abs(a - b) > 0.01 then
		error(`{what or "value"}: expected ~{b}, got {tostring(a)}`, 2)
	end
end
local function has(s: any, part: string)
	if type(s) ~= "string" or not string.find(s, part, 1, true) then
		error(`expected "{part}" in: {tostring(s)}`, 2)
	end
end

local function copy(v: any): any
	if type(v) ~= "table" then
		return v
	end
	local o = {}
	for k, x in v do
		o[k] = copy(x)
	end
	return o
end

-- ── a Design and its stand-in store ─────────────────────────────────────

local function design(children: { any }): any
	local d = { did = "d1", version = 7, doc = { version = "1.0", children = children }, rootv = {} }
	d.saved = copy(d.doc)
	return d
end

local function store(): any
	local S = { commits = {}, rollbacks = 0 }
	function S.commit(d, label, by, chat, join, quiet)
		d.version += 1
		d.saved = copy(d.doc)
		table.insert(S.commits, { label = label, by = by, chat = chat, join = join, quiet = quiet })
		local roots = {}
		for _, n in d.doc.children do
			roots[n.id] = d.version
		end
		return { version = d.version, roots = roots, seq = #S.commits }
	end
	function S.rollback(d)
		S.rollbacks += 1
		d.doc = copy(d.saved)
	end
	return S
end

local function deps(S: any): any
	return { Edit = Edit, Designs = S, Svg = Svg, AgentFx = false }
end

local function card(): { any }
	return {
		{ id = "page", type = "frame", name = "Page", x = 0, y = 0, width = 800, height = 600, children = {
			{ id = "hero", type = "frame", name = "Hero", x = 10, y = 20, width = 400, height = 400, children = {
				{ id = "old", type = "rectangle", name = "Keep me", x = 5, y = 5, width = 20, height = 20, fill = "#ff0000" },
			} },
			{ id = "box", type = "rectangle", name = "Box", x = 500, y = 0, width = 10, height = 10, fill = "#000000" },
			{ id = "lock", type = "frame", name = "Locked", locked = true, x = 0, y = 450, width = 100, height = 100, children = {
				{ id = "inlock", type = "frame", name = "Inner", x = 0, y = 0, width = 50, height = 50 },
			} },
			{ id = "row", type = "frame", name = "Row", layout = "horizontal", padding = { 10, 20 }, x = 0, y = 0, width = 240, height = 120, children = {
				{ id = "chip", type = "rectangle", name = "Chip", width = 30, height = 30, fill = "#00ff00" },
			} },
		} },
		{ id = "col", type = "frame", name = "Column", layout = "vertical", x = 1000, y = 0, width = 300, height = 500, children = {
			{ id = "grow", type = "frame", name = "Grow", width = "fill_container", height = 150 },
		} },
	}
end

local SVG = [[<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50">
  <title>Badge</title>
  <rect x="0" y="0" width="100" height="50" fill="#123456" stroke="#ffffff" stroke-width="2"/>
  <circle cx="50" cy="25" r="10" fill="#abcdef"/>
  <text x="10" y="30" font-size="10" fill="#000">Hi</text>
</svg>]]

local function child(d: any, parent: string, i: number): any
	local draft = Edit.draft(d)
	return draft:find(parent).node.children[i]
end

local function find_type(n: any, t: string): any?
	if n.type == t then
		return n
	end
	for _, c in (n.children or {}) do
		local f = find_type(c, t)
		if f then
			return f
		end
	end
	return nil
end

-- ── tests ───────────────────────────────────────────────────────────────

test("adds a scaled, centred wrapper inside the Frame and keeps the rest", function()
	local d, S = design(card()), store()
	local told = {}
	local res = Put(d, { did = "d1", target = "hero", expectedVersion = 7, svg = SVG }, "chat-a", function(...)
		table.insert(told, { ... })
	end, deps(S))
	eq(res.error, nil, "error")
	eq(res.did, "d1")
	eq(res.version, 8)
	eq(res.target, "hero")
	near(res.scale, 4)
	near(res.width, 400)
	near(res.height, 200)
	near(res.x, 0)
	near(res.y, 100)
	local kids = Edit.draft(d):find("hero").node.children
	eq(#kids, 2, "hero children")
	eq(kids[1].id, "old", "existing child kept first")
	eq(kids[1].name, "Keep me")
	eq(kids[1].width, 20, "existing child untouched")
	local w = kids[2]
	eq(w.id, res.id, "wrapper id")
	eq(w.type, "frame")
	eq(w.name, "Badge")
	eq(w.clip, true)
	eq(w.absolute, nil, "no absolute without a layout")
	local rect = find_type(w, "rectangle")
	near(rect.width, 400, "rect scaled natively")
	near(rect.height, 200)
	local text = find_type(w, "text")
	near(text.fontSize, 40, "text scaled natively")
	-- siblings and ids elsewhere untouched
	eq(Edit.draft(d):find("box").node.width, 10)
	eq(#S.commits, 1)
	eq(S.commits[1].by, "agent")
	eq(S.commits[1].chat, "chat-a")
	eq(S.commits[1].join, nil, "own undo step")
	eq(#told, 1, "told once")
	eq(told[1][1], d)
	eq(told[1][2].version, 8)
	eq(told[1][3], "agent")
	eq(told[1][5], "chat-a")
	eq(told[1][6][1], res.id, "flash")
end)

test("name overrides the title; two calls are two undo steps", function()
	local d, S = design(card()), store()
	local a = Put(d, { target = "hero", expectedVersion = 7, svg = SVG, name = "Logo" }, nil, nil, deps(S))
	eq(a.error, nil)
	eq(a.name, "Logo")
	local b = Put(d, { target = "hero", expectedVersion = 8, svg = SVG }, nil, nil, deps(S))
	eq(b.error, nil)
	eq(b.version, 9)
	eq(#S.commits, 2)
	local kids = Edit.draft(d):find("hero").node.children
	eq(#kids, 3)
	eq(kids[2].id, a.id, "first wrapper kept")
	eq(kids[3].id, b.id)
	if a.id == b.id then
		error("ids must differ")
	end
end)

test("tall SVG fits the height", function()
	local d, S = design(card()), store()
	local res = Put(d, { target = "hero", expectedVersion = 7, svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 40"><rect width="10" height="40" fill="#000"/></svg>' }, nil, nil, deps(S))
	eq(res.error, nil)
	near(res.width, 100)
	near(res.height, 400)
	near(res.x, 150)
	near(res.y, 0)
end)

test("layout Frame: absolute, inside its padding, others kept", function()
	local d, S = design(card()), store()
	local res = Put(d, { target = "row", expectedVersion = 7, svg = SVG }, nil, nil, deps(S))
	eq(res.error, nil)
	-- inner box 200 × 100 at (20, 10): 100×50 → ×2
	near(res.scale, 2)
	near(res.x, 20)
	near(res.y, 10)
	local w = child(d, "row", 2)
	eq(w.absolute, true)
	eq(child(d, "row", 1).id, "chip")
end)

test("measured size for fill_container", function()
	local d, S = design(card()), store()
	local res = Put(d, { target = "grow", expectedVersion = 7, svg = SVG }, nil, nil, deps(S))
	eq(res.error, nil)
	-- laid out 300 × 150: 100×50 → ×3
	near(res.width, 300)
	near(res.height, 150)
end)

test("no viewBox: width and height become the viewBox", function()
	local d, S = design(card()), store()
	local res = Put(d, { target = "hero", expectedVersion = 7, svg = '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect x="10" y="10" width="20" height="20" fill="#000"/></svg>' }, nil, nil, deps(S))
	eq(res.error, nil)
	near(res.scale, 10)
	local rect = find_type(child(d, "hero", 2), "rectangle")
	near(rect.x, 100)
	near(rect.width, 200)
end)

test("prolog with comments and DOCTYPE, quoted '>' in attributes", function()
	local text = '<?xml version="1.0"?>\n<!-- <svg width="1"> not this -->\n<!DOCTYPE svg [ <!ENTITY a "b"> ]>\n'
		.. '<svg xmlns="http://www.w3.org/2000/svg" data-x="a>b" width="20" height="10"><rect width="20" height="10" fill="#000"/></svg>'
	local d, S = design(card()), store()
	local res = Put(d, { target = "hero", expectedVersion = 7, svg = text }, nil, nil, deps(S))
	eq(res.error, nil)
	near(res.width, 400)
	near(res.height, 200)
	local rect = find_type(child(d, "hero", 2), "rectangle")
	near(rect.width, 400)
end)

test("unreadable viewBox is replaced by the size it drew at", function()
	local d, S = design(card()), store()
	local res = Put(d, { target = "hero", expectedVersion = 7, svg = '<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="nope"><rect width="20" height="20" fill="#000"/></svg>' }, nil, nil, deps(S))
	eq(res.error, nil)
	near(res.scale, 20)
	near(find_type(child(d, "hero", 2), "rectangle").width, 400)
end)

test("version must be given and current", function()
	local d, S = design(card()), store()
	local r1 = Put(d, { target = "hero", svg = SVG }, nil, nil, deps(S))
	has(r1.error, "expectedVersion")
	eq(r1.version, 7)
	local r2 = Put(d, { target = "hero", expectedVersion = 6, svg = SVG }, nil, nil, deps(S))
	has(r2.error, "Design changed")
	eq(r2.version, 7)
	eq(r2.did, "d1")
	eq(#S.commits, 0)
end)

test("bad targets", function()
	local d, S = design(card()), store()
	local function try(target: any, part: string)
		local r = Put(d, { target = target, expectedVersion = 7, svg = SVG }, nil, nil, deps(S))
		has(r.error, part)
		eq(r.version, 7)
	end
	try(nil, "needs target")
	try("", "needs target")
	try("nope", "no layer")
	try("box", "pick a Frame")
	try("lock", "locked")
	try("inlock", "inside the locked")
	try("inst/child", "inside an Instance")
	eq(#S.commits, 0)
end)

test("bad SVG leaves the Design alone", function()
	local d, S = design(card()), store()
	local before = #Edit.draft(d):find("hero").node.children
	for _, text in { "", "   ", "<html></html>", "not xml", '<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0"></svg>' } do
		local r = Put(d, { target = "hero", expectedVersion = 7, svg = text }, nil, nil, deps(S))
		if not r.error then
			error("expected an error for " .. text)
		end
		eq(r.version, 7)
	end
	local r = Put(d, { target = "hero", expectedVersion = 7, svg = 42 }, nil, nil, deps(S))
	has(r.error, "needs svg")
	r = Put(d, { target = "hero", expectedVersion = 7, svg = SVG, name = 5 }, nil, nil, deps(S))
	has(r.error, "name")
	eq(#Edit.draft(d):find("hero").node.children, before)
	eq(#S.commits, 0)
	eq(d.version, 7)
end)

test("a Frame with no area is refused", function()
	local d, S = design({ { id = "z", type = "frame", name = "Zero", x = 0, y = 0, width = 0, height = 100 } }), store()
	local r = Put(d, { target = "z", expectedVersion = 7, svg = SVG }, nil, nil, deps(S))
	has(r.error, "no area")
end)

test("too deep: rolled back, error, nothing committed", function()
	local root = { id = "n1", type = "frame", name = "N1", x = 0, y = 0, width = 100, height = 100 }
	local cur = root
	for i = 2, 47 do
		local nxt = { id = "n" .. i, type = "frame", name = "N" .. i, x = 0, y = 0, width = 100, height = 100 }
		cur.children = { nxt }
		cur = nxt
	end
	local d, S = design({ root }), store()
	local nested = '<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><g><g><rect width="5" height="5" fill="#000"/></g></g></svg>'
	local r = Put(d, { target = "n47", expectedVersion = 7, svg = nested }, nil, nil, deps(S))
	has(r.error, "couldn't be added")
	eq(#S.commits, 0)
	eq(Edit.draft(d):find("n47").node.children, nil)
end)

test("commit failure rolls back and reports", function()
	local d, S = design(card()), store()
	S.commit = function()
		error("db gone")
	end
	local r = Put(d, { target = "hero", expectedVersion = 7, svg = SVG }, nil, nil, deps(S))
	has(r.error, "db gone")
	eq(S.rollbacks, 1)
	eq(#Edit.draft(d):find("hero").node.children, 1)
end)

test("tell_changed errors don't fail a saved call", function()
	local d, S = design(card()), store()
	local r = Put(d, { target = "hero", expectedVersion = 7, svg = SVG }, nil, function()
		error("emit broke")
	end, deps(S))
	eq(r.error, nil)
	eq(r.version, 8)
end)

print(`svg_target: {passed} passed, {failed} failed`)
if failed > 0 then
	error("svg_target tests failed")
end
