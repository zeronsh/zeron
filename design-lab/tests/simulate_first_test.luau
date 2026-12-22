--!nonstrict
-- (the Simulate repair) An agent's snippet runs where nothing may wait (zeron.eval): a database
-- read there fails with "attempt to yield across metamethod/C-call boundary". After a restart a
-- stored custom shader's source isn't held until a Screen using it was shown, so Simulate as the
-- first call, which draws every Screen, asked the database inside the snippet. Here every
-- database call made inside a snippet fails as it does in Zeron.
--   from an assembled copy, with build/design-lab/zeron.luau giving tests/review_support.luau's zeron:
--   luau design-lab/tests/simulate_first_test.luau

local S = require("./review_support")
local Steps = require("./workspace_db")
local z = S.zeron
Steps.wrap(z)
S.use("simulate_first")
z.serve = function() end
z.tool = function() end
z.emit = function() end
z.task = nil
z.measure_text = function(s, o)
	return #s * (o.size or 14) * 0.55, (o.line_height or (o.size or 14) * 1.2)
end
local inside = false
local SNIPPET: any = nil
z.eval = function(_text, o)
	inside = true
	local r = table.pack(pcall(SNIPPET, o.env))
	inside = false
	return table.unpack(r, 1, r.n)
end
for _, k in { "query", "exec" } do
	local f = z.db[k]
	z.db[k] = function(...)
		if inside then
			error("attempt to yield across metamethod/C-call boundary", 0)
		end
		return f(...)
	end
end

local Service = require("../build/design-lab/service")
local Designs = require("../build/design-lab/engine/designs")
local Agent = require("../build/design-lab/engine/agent")
local Shader = require("../build/design-lab/engine/lab_shader")
S.Designs = Designs
local _ = Service
local test, ok = S.test, S.ok

local GOOD = [[/** @resolution */
uniform vec2 u_resolution;
/** @time */
uniform float u_time;
/**
 * @label Tint
 * @color
 * @default #ff8800
 */
uniform vec3 u_tint;
/**
 * @default 0.5
 * @range 0, 2
 */
uniform float u_speed;
/** @default true */
uniform bool u_glow;
uniform ivec2 u_cells;
/** @content */
uniform sampler2D u_content;
/** @sdf */
uniform sampler2D u_shape;
uniform sampler2D u_pic;
void main() {
  vec2 uv = gl_FragCoord.xy / u_resolution;
  gl_FragColor = vec4(u_tint * uv.x, 1.0);
}
]]

test("Simulate as the first call after a restart, on a board with a stored custom shader not shown yet", function()
	-- stored by an earlier start: the row is there, nothing of it is held
	local key = Shader.hash(GOOD)
	z.db.exec("CREATE TABLE IF NOT EXISTS lab_shaders (key TEXT PRIMARY KEY, source TEXT NOT NULL, name TEXT, at INTEGER)"):await()
	z.db.exec("INSERT INTO lab_shaders (key, source, name, at) VALUES (?, ?, ?, ?)", { key, GOOD, "glow.glsl", 1 }):await()
	local fill = Shader.fill(key, { path = "shaders/glow.glsl" })
	local doc = { version = "1.0", children = {
		{ id = "s1", name = "Home", type = "frame", x = 0, y = 0, width = 400, height = 300, children = {
			{ id = "glow", name = "Glow", type = "rectangle", x = 10, y = 10, width = 200, height = 120, fill = fill },
			{ id = "go", name = "Go", type = "text", content = "Next", x = 10, y = 200, fontSize = 14, fill = "#000000",
				interactions = { { trigger = "click", action = "navigate", target = "s2" } } },
		} },
		{ id = "s2", name = "Next", type = "frame", x = 500, y = 0, width = 400, height = 300, children = {} },
	} }
	local d = Designs.create("Shader board", doc)
	SNIPPET = function(env)
		return env.Simulate("s1", { { click = "go" } })
	end
	local fine, r = pcall(Agent.execute, z, d, "(test)", "Simulate", "chat-1", { comments = {} })
	local why = if not fine then tostring(r) elseif type(r) == "table" and r.error then tostring(r.error) else nil
	ok(why == nil, "Simulate runs: " .. tostring(why))
end)


test("no function a snippet can call asks the database or waits (each called once with ordinary arguments)", function()
	local d = Designs.create("Every function", { version = "1.0", children = {
		{ id = "a", name = "A", type = "frame", x = 0, y = 0, width = 300, height = 200, children = {
			{ id = "t", name = "Title", type = "text", content = "Hello", x = 10, y = 10, fontSize = 14, fill = "#000000" },
			{ id = "r", name = "Box", type = "rectangle", x = 10, y = 50, width = 40, height = 40, fill = "#ff0000" },
		} },
		{ id = "b", name = "B", type = "frame", x = 400, y = 0, width = 300, height = 200, children = {} },
	} })
	local ARGS: { [string]: { any } } = {
		Update = { "t", { content = "x" } }, Insert = { "a", { type = "rectangle", x = 1, y = 1, width = 5, height = 5 } }, Delete = { "r" },
		Move = { "t", "b" }, Duplicate = { "a" }, Copy = { "t", "b" }, Replace = { "t", { type = "ellipse", width = 5, height = 5 } },
		Get = { "a" }, FindByName = { "Title" }, FindAll = { function() return true end }, TakeScreenshot = { "a" },
		Simulate = { "a", {} }, Export = { "a", { format = "png" } }, CheckSmart = { "a" }, CheckFits = { "t", 100, 20 },
		ReadAsset = { "notes.md" }, WriteAsset = { "notes.md", "hi" }, Sources = {}, Pages = {}, TreeSummary = { "a" },
	}
	local yielded, tried = {}, 0
	SNIPPET = function(env)
		local names = {}
		for name, f in env do
			if type(f) == "function" and string.match(name, "^%u") then
				table.insert(names, name)
			end
		end
		table.sort(names)
		for _, name in names do
			tried += 1
			local okc, e = pcall(env[name], table.unpack(ARGS[name] or {}))
			if not okc and string.find(tostring(e), "yield across", 1, true) then
				table.insert(yielded, name)
			end
		end
	end
	pcall(Agent.execute, z, d, "(test)", "Every function", "chat-2", { comments = {} })
	ok(tried > 30, `functions tried: {tried}`)
	ok(#yielded == 0, "these ask the database inside a snippet: " .. table.concat(yielded, ", "))
end)

S.finish()
