--!nonstrict
-- New ids (design-lab/repairs/ids.py), from clocks that gave the old generator of
-- engine/util.luau a cycle of 220 and of 247 numbers: it ran out of layer ids after 763, and the
-- 48th Design was looked for for ever. Every loop here ends, on that generator too.
-- The two modules are the assembled ones (E = design-lab/build/design-lab/engine):
--   luau design-lab/tests/ids_test.luau -a "$(cat $E/util.luau)" "$(cat $E/file_link.luau)"
local util_src, link_src = ...
assert(util_src and link_src, "pass engine/util.luau and engine/file_link.luau")

local S = require("./review_support")
local U = require("../build/design-lab/engine/util")
local Designs = require("../build/design-lab/engine/designs")
local FileRules = require("../build/design-lab/engine/file_rules")
Designs.init(S.zeron)
S.Designs = Designs
local test, eq, ok = S.test, S.eq, S.ok

-- { os.clock(), os.time() } as the module loads
local SHORT = { { 4453.76518, 1797300000 }, { 8831.007284, 1797300000 } }
local USUAL = { { 4321.5, 1797300000 }, { 0, 0 }, { 0.25, 2147483646 }, { 90000.123456, 1800000000 } }

local function load(src: string, name: string, env: any): any
	local f = assert(loadstring(src, name))
	setfenv(f, setmetatable(env, { __index = getfenv() }))
	return f()
end
local function util(clock: number, time: number, random: number?): any
	return load(util_src, "util", {
		os = { clock = function() return clock end, time = function() return time end },
		math = setmetatable({ random = function(a: number, b: number) return a + (random or 0) % (b - a + 1) end }, { __index = math }),
	})
end

test("100,000 layer ids in one Design from any start, none twice, all as before", function()
	for _, start in { table.unpack(SHORT), table.unpack(USUAL) } do
		local taken = {}
		local u = util(start[1], start[2])
		for k = 1, 100000 do
			local good, id = pcall(u.new_id, taken)
			ok(good, `clock {start[1]}: after {k - 1} ids: {tostring(id)}`)
			ok(not taken[id] and string.match(id, "^[a-z0-9]+$") and #id >= 5 and #id <= 8, id)
			taken[id] = true
		end
	end
end)

test("the generator: exact, and starts close together share no ids", function()
	ok(2147483646 * 48271 < 2 ^ 53, "the largest product")
	ok((90000 * 366 * 1e6) + 2 ^ 33 + 2 ^ 31 < 2 ^ 53, "the largest start: a PC on for a year")
	-- a microsecond, a second and nothing but the random part apart
	local starts = { util(5000, 1797300000), util(5000.000001, 1797300000), util(5001, 1797300001), util(5000, 1797300000, 777), util(5000, 1797300000, 1234567) }
	local of, both = {}, 0
	for k, u in starts do
		for _ = 1, 2000 do
			local id = u.new_id({})
			if of[id] ~= nil and of[id] ~= k then
				both += 1
			end
			of[id] = k
		end
	end
	ok(both <= 3, `{both} of 10,000 ids in two services`) -- (chance: 0.7)
end)

-- Designs.create with ids from `new_id`; more than `most` asked for one Design fails
local function creating(new_id: (any) -> string, count: number, most: number): (number, any)
	S.use("ids" .. tostring(math.random()))
	local real, asked, made = U.new_id, 0, 0
	U.new_id = function(taken)
		asked += 1
		if asked > most then
			error(`{most} ids asked for one Design`)
		end
		return new_id(taken)
	end
	local good, e = pcall(function()
		for _ = 1, count do
			asked = 0
			Designs.create("D", { version = "1.0", children = {} })
			made += 1
		end
	end)
	U.new_id = real
	return made, if good then nil else e
end

test("1,000 Designs from any start, each with its own id, as before", function()
	for _, start in { SHORT[1], SHORT[2], USUAL[1] } do
		local made, e = creating(util(start[1], start[2]).new_id, 1000, 1000)
		ok(e == nil, `clock {start[1]}: after {made} Designs: {tostring(e)}`)
		local seen = {}
		for _, r in Designs.list() do
			ok(not seen[r.did] and string.match(r.did, "^d[a-z0-9]+$") and #r.did == 11, r.did)
			seen[r.did] = true
		end
	end
end)

test("ids there are stay, and a new one is compared with them", function()
	local a, b = util(SHORT[1][1], SHORT[1][2]), util(SHORT[1][1], SHORT[1][2])
	local first = a.new_id({})
	eq(a.new_id == b.new_id, false)
	ok(b.new_id({ [first] = true }) ~= first, "the same start, its first id taken")
	-- a Design's
	S.use("ids kept")
	local old = Designs.create("Old", { version = "1.0", children = { { id = "kept", type = "rectangle" } } })
	local halves, n = { string.sub(old.did, 2, 6), string.sub(old.did, 7, 11), "fresh", "ident" }, 0
	local real = U.new_id
	U.new_id = function()
		n += 1
		return halves[n]
	end
	local good, new = pcall(Designs.create, "New")
	U.new_id = real
	ok(good, tostring(new))
	eq(new.did, "dfreshident", "the next try, not the taken one")
	S.Designs.forget_all()
	eq(Designs.get(old.did).doc.children[1].id, "kept")
end)

test("ids that only repeat: an error that says so, never for ever", function()
	local made, e = creating(function() return "aaaaa" end, 3, 1000)
	eq(made, 1)
	ok(string.find(tostring(e), "couldn't make a fresh id for a new Design", 1, true), tostring(e))

	-- a recovery copy's id, with a random that always says the same
	local asked = 0
	local Link = load(link_src, "file_link", {
		require = function(name: string): any
			return if name == "./designs" then Designs elseif name == "./file_rules" then FileRules elseif name == "./files" then { write = function() return "{}" end } else {}
		end,
		os = { time = function() return 1797300000 end },
		math = setmetatable({ random = function()
			asked += 1
			if asked > 1000 then
				error("1000 ids asked for one copy")
			end
			return 7
		end }, { __index = math }),
	})
	S.use("ids recovery")
	local d = Designs.create("R", { version = "1.0", children = {} })
	eq(Link.snapshot(d.did, "save").id, "r1797300000-0-000007")
	local good, why = pcall(Link.snapshot, d.did, "save")
	ok(not good and string.find(tostring(why), "couldn't make a fresh id for a recovery copy", 1, true), tostring(why))
end)

S.finish()
