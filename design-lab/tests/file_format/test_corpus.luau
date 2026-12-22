--!nonstrict
-- The real corpus: the reference editor's sample documents and design-system libraries
-- (classic design file) and the shader-library examples (id-less node lists).
-- Each converts, draws through Vu's resolve/layout/scene, and comes back
-- unchanged.
local L = require("./lib")
local DesignFile, J = L.DesignFile, L.J
local fixtures = require((...) .. "/all")

local VU = { frame = true, instance = true, rectangle = true, text = true, ellipse = true, polygon = true, path = true, icon = true }

local names = {}
for k in fixtures do
	table.insert(names, k)
end
table.sort(names)

local function ids_ok(design: any): (boolean, string?)
	local seen = {}
	local comps = {}
	local bad = nil
	L.walk(design.children, function(n)
		if type(n.id) ~= "string" or string.find(n.id, "/", 1, true) then
			bad = "bad id " .. tostring(n.id)
		elseif seen[n.id] then
			bad = "dup id " .. n.id
		end
		seen[n.id] = true
		if not VU[n.type] then
			bad = "type " .. tostring(n.type)
		end
		if n.type == "frame" and n.reusable == true then
			comps[n.id] = true
		end
	end)
	if bad then
		return false, bad
	end
	L.walk(design.children, function(n)
		if n.type == "instance" and not comps[n.ref] then
			bad = "instance " .. n.id .. " -> " .. tostring(n.ref)
		end
	end)
	return bad == nil, bad
end

for _, name in names do
	local text = fixtures[name]
	local src = J.decode(text)
	local t0 = os.clock()
	local opts = {
		asset = function(url)
			return "asset:" .. url
		end,
		shader = function(sname, sh)
			assert(type(sh.url) == "string")
			return "still:" .. sname
		end,
	}
	local design, warnings = DesignFile.fromDesignFile(J.decode(text), opts)
	L.check(design ~= nil, name .. ": converts")
	if not design then
		continue
	end
	local ok, why = ids_ok(design)
	L.check(ok, name .. ": ids, types and refs (" .. tostring(why) .. ")")
	if type(src) == "table" and src.variables then
		local n, m = 0, 0
		for _ in src.variables do
			n += 1
		end
		for _ in (design.tokens or {}) do
			m += 1
		end
		L.check(n == m, name .. `: {n} variables -> {m} tokens`)
	end
	-- stored as zeron.db stores it, drawn as the service draws it
	design = L.stored(design)
	local problems, items = L.draw(design)
	local serious = 0
	for _, p in problems do
		if not string.find(p.message, "Token the Design doesn't have", 1, true) then
			serious += 1
			if serious <= 3 then
				print("  problem", p.node, p.message)
			end
		end
	end
	L.check(serious == 0, name .. `: Vu resolves it without problems ({serious})`)
	L.check(items > 0, name .. ": draws")
	-- and back
	local back, w2 = DesignFile.toDesignFile(design, { form = if name:sub(1, 3) == "ex_" then "example" else nil })
	if name:sub(1, 3) == "ex_" then
		-- examples come back with the ids they were given
		local function strip(l)
			for _, n in l do
				if type(n) == "table" then
					n.id = nil
					strip(n.children or {})
				end
			end
		end
		strip(back)
	end
	local d = L.diff(src, L.stored(back), 6)
	L.check(#d == 0, name .. ": round trip unchanged\n    " .. table.concat(d, "\n    "))
	print(string.format("  %-34s %6d items %4d problems %5.0f ms  %s", name, items, #problems, (os.clock() - t0) * 1000, table.concat(warnings, " | "):sub(1, 160)))
end

L.done("corpus")
