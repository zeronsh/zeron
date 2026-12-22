local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- luau design-lab/tests/p15_engine_test.luau -a "$(cat design-lab/overlay/engine/ext/p15_shaders.luau)" "$(cat design-lab/overlay/engine/lab_shader.luau)"
-- Lane 15's service calls and the design_shader agent tool against stub
-- storage and a stub edit path: content-addressed sources, layer info,
-- stills under their own url, and edits that commit once with a version check.
local ext_src, shader_src = ...
assert(type(ext_src) == "string" and type(shader_src) == "string", "pass both modules with -a")

local rows = {}
local sql = {
	exec = function(q: string, a: any)
		if string.find(q, "^INSERT") and not rows[a[1]] then rows[a[1]] = { source = a[2] } end
	end,
	query = function(_q: string, a: any)
		local r = rows[a[1]]
		return if r then { r } else {}
	end,
}
local LIB = "/** @default 0.5\n * @range 0, 1 */\nuniform float u_amount;\nvoid main(){ gl_FragColor = vec4(u_amount); }\n"
local function with_env(src: string, map: { [string]: any }): any
	local mod = assert(loadstring(src))
	setfenv(mod, setmetatable({ require = function(name: string)
		local v = map[name]
		if v == nil then error("unexpected require " .. name) end
		return if type(v) == "function" and map["__call_" .. name] then v() else v
	end }, { __index = getfenv() }))
	return mod()
end
local Shader = with_env(shader_src, { ["./designs"] = { sql = sql } })

-- The design and the edit path.
local doc = { children = { { id = "n1", type = "frame", fill = { { type = "color", color = "#fff" } } },
	{ id = "t1", type = "text", fill = { { type = "color", color = "#000" } } } } }
local d = { did = "d1", version = 1, doc = doc }
local commits, links = {}, {}
local function find(id: string): any
	for _, n in doc.children do
		if n.id == id then return n end
	end
	return nil
end
local Edit = { draft = function(_d)
	return { find = function(_s, id) local n = find(id); return if n then { node = n } else nil end, finish = function() end }
end }
local Ops = { run = function(_draft, ops)
	for _, op in ops do
		local n = assert(find(op.id), "no node")
		for k, v in op.props do n[k] = v end
	end
	return { made = true }
end }
local Designs = {
	commit = function(dd, label) dd.version += 1; table.insert(commits, label); return {} end,
	rollback = function() end,
}
local Images = {
	put = function(b) return { key = "img-" .. #b .. "-abcdefghijkl" } end,
	link = function(did, url, key) links[url] = { did = did, key = key } end,
	links = function() return { ["photo.png"] = "img:k1", ["lab:custom/x"] = "img:k2", ["\0gif\0a"] = true } end,
}
local catalog = { { id = "shader/amount", kind = "shader", body = "bamount", title = "Amount", picture = "p1" } }
local Ext = with_env(ext_src, {
	["../lab_shader"] = Shader, ["../designs"] = Designs, ["../images"] = Images, ["../edit"] = Edit, ["../ops"] = Ops,
	["../../catalog"] = catalog, ["../pack/bamount"] = LIB, ["../image_effects"] = {},
	["../library"] = { material = function(id) return { type = "image", url = "lab:" .. id } end },
})

-- (the tool's uniforms action round-trips a paint through json: a deep copy here)
local function deep(v: any): any
	if type(v) ~= "table" then return v end
	local o = {}
	for k, x in v do o[k] = deep(x) end
	return o
end
local served, tool = {}, nil
local changed = 0
Ext.install({
	zeron = { json = {
		decode = function(s)
			if type(s) == "table" then return deep(s.__v) end
			assert(s == '{"u_amount":0.25}', s)
			return { u_amount = 0.25 }
		end,
		encode = function(v) return { __v = v } end,
	}, tool = function(t) tool = t end },
	serve = function(name, fn) served[name] = fn end,
	held = function(did) assert(did == "d1", "unknown did"); return d end,
	exclusive = function(_did, fn) return fn() end,
	tell_changed = function() changed += 1 end,
	emit = function() end,
})
local passed = 0
local function test(name: string, fn: () -> ())
	local ok, e = pcall(fn)
	if not ok then error(name .. ": " .. tostring(e), 0) end
	passed += 1
end

local GOOD = "/** @color */\nuniform vec3 u_c;\nvoid main(){ gl_FragColor = vec4(u_c, 1.0); }\n"
local KEY

test("check and store", function()
	local r = served.shader_check({ source = "void main(){}" })
	assert(#r.errors == 1)
	local s = served.shader_store({ source = GOOD, name = "Tint.glsl" })
	assert(s.key and #s.errors == 0 and s.path == "shaders/tint.glsl" and s.uniforms[1].kind == "color")
	KEY = s.key
	local bad = served.shader_store({ source = "nope" })
	assert(bad.key == nil and #bad.errors > 0)
	assert(not pcall(served.shader_store, {}), "needs a source")
	assert(served.shader_source({ key = KEY }).source == GOOD)
	assert(served.shader_source({ library = "shader/amount" }).source == LIB)
	assert(served.shader_source({ key = "ffff" }).error)
end)

test("a library shader becomes an editable copy", function()
	local r = served.shader_from_library({ id = "shader/amount" })
	assert(r.key and r.path == "shaders/amount.glsl" and r.uniforms[1].name == "u_amount")
	assert(not pcall(served.shader_from_library, { id = "shader/none" }))
end)

test("agent tool: apply a fill, then an effect, then values", function()
	local r = tool.run({ action = "apply", did = "d1", target = "n1", source = GOOD, name = "tint", uniforms = '{"u_amount":0.25}' }, { chat = "c" })
	assert(r.version == 2 and r.key == KEY and r.path == "shaders/tint.glsl", tostring(r.error))
	local n = find("n1")
	assert(#n.fill == 2 and n.fill[2].url == "lab:custom/" .. KEY and n.fill[2][SavedNames.KEY].shader.uniforms.u_amount == 0.25)
	assert(commits[1] == "Add shader fill" and changed == 1)
	local stale = tool.run({ action = "apply", did = "d1", target = "n1", key = KEY, as = "effect", expectedVersion = 1 }, {})
	assert(stale.error and stale.version == 2, "a stale version is refused")
	local e = tool.run({ action = "apply", did = "d1", target = "n1", key = KEY, as = "effect", expectedVersion = 2 }, {})
	assert(e.version == 3 and n.effect[1].labKey == KEY)
	assert(tool.run({ action = "apply", did = "d1", target = "t1", key = KEY, as = "effect" }, {}).error, "text takes no effect")
	local lib = tool.run({ action = "apply", did = "d1", target = "t1", library = "shader/amount" }, {})
	assert(lib.key and find("t1").fill[2].url == "lab:custom/" .. lib.key)
	assert(tool.run({ action = "apply", did = "d1", target = "n1", source = "broken" }, {}).errors)
	assert(tool.run({ action = "apply", did = "d1", target = "zz", source = GOOD }, {}).error == "Layer not found")
	assert(tool.run({ action = "check", source = GOOD }).errors[1] == nil)
	assert(#tool.run({ action = "list", did = "d1" }).shaders == 2)
	local read = tool.run({ action = "read", did = "d1", target = "n1" })
	assert(#read.layers == 2 and read.layers[1].where == "fill" and read.layers[2].where == "effect")
	assert(tool.run({ action = "bogus", did = "d1", target = "n1" }).error)
	local before = d.version
	local u = tool.run({ action = "uniforms", did = "d1", target = "n1", uniforms = { u_c = "#112233" }, time = 4 }, {})
	assert(u.version == before + 1, tostring(u.error))
	assert(n.fill[2][SavedNames.KEY].shader.uniforms.u_c == "#112233" and n.fill[2][SavedNames.KEY].shader.uniforms.u_amount == 0.25)
	assert(n.fill[2][SavedNames.KEY].labTime == 4)
	local ue = tool.run({ action = "uniforms", did = "d1", target = "n1", as = "effect", index = 1, uniforms = { u_c = "#445566" } }, {})
	assert(ue.version == before + 2 and n.effect[1].uniforms.u_c == "#445566")
	assert(tool.run({ action = "uniforms", did = "d1", target = "n1", index = 9, uniforms = {} }, {}).error)
end)

test("info for the inspector", function()
	local i = served.shader_info({ did = "d1", id = "n1" })
	assert(i.version == d.version and i.kind == "frame" and i.image == false)
	assert(#i.layers == 2 and i.layers[1].key == KEY and i.layers[1].uniforms[1].kind == "color")
	assert(#i.pictures == 1 and i.pictures[1].url == "photo.png", "Lab posters and gif flags are not pictures")
	assert(#i.used >= 1)
	assert(not pcall(served.shader_info, { did = "d1", id = "zz" }))
end)

test("a still gets a url of its own", function()
	local r = served.shader_still({ did = "d1", key = KEY, base64 = "iVBORw0KGgo" })
	assert(string.match(r.url, "^lab:custom/" .. KEY .. "%.%w+$") and links[r.url].key == r.key)
	assert(Shader.key_of_fill({ url = r.url }) == KEY)
	assert(not pcall(served.shader_still, { did = "d1", key = "ffff", base64 = "x" }))
end)

test("suggestions and library fills", function()
	assert(served.shader_suggest({}).shaders[1].id == "shader/amount")
	assert(served.shader_library_fill({ id = "shader/amount" }).fill.url == "lab:shader/amount")
	assert(not pcall(served.shader_library_fill, { id = "../x" }))
end)

print(`p15_engine_test: {passed} passed`)
