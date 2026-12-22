--!nonstrict
-- The plugin side of review_host_e2e: the assembled Design Lab service
-- (service.luau with every engine extension, lanes 28 and 29 included) on
-- the in-memory zeron of review_support, with one private fixture Design.
-- tests/review_host/ (the real `zeron plugin design-review` loop) feeds it
-- through a Luau REPL on a pipe:
--   B = require("./tests/review_host_bridge")     prints "@@ready"
--   B.h("<hex of {m, args}>")                      prints "@@<json reply>"
-- The reply has the shape of CALL_PLUGIN_SERVICE: {ok, value} or {ok=false,
-- message}. Needs build/design-lab/zeron.luau replaced by
--   return function() return require("../../tests/review_support").zeron end
-- in the private copy (review_host/run.sh does it).

local S = require("./review_support")
local Steps = require("./workspace_db")
local z = S.zeron
Steps.wrap(z)
S.use("lab")

-- SQLite upserts the fake db lacks, as review_share's db_store sends them
-- (same effect on these key/value tables).
do
	local exec = z.db.exec
	z.db.exec = function(sql: string, params: any?)
		local upsert = string.match(sql, "^(INSERT INTO review_kv .-) ON CONFLICT%(k%) DO UPDATE SET v = excluded%.v$")
		if upsert then
			exec("DELETE FROM review_kv WHERE k = ?", { params[1] }):await()
			return exec(upsert, params)
		end
		local plain = string.match(sql, "^(INSERT INTO review_blobs .-) ON CONFLICT%(h%) DO NOTHING$")
		if plain then
			if z.db.query("SELECT h FROM review_blobs WHERE h = ?", { params[1] }):await()[1] then
				return { await = function() return nil end }
			end
			return exec(plain, params)
		end
		return exec(sql, params)
	end
end

local served: { [string]: (any) -> any } = {}
local events: { any } = {}
z.serve = function(name, fn)
	served[name] = fn
end
local tools: { [string]: any } = {}
z.tool = function(t)
	if type(t) == "table" and type(t.name) == "string" then
		tools[t.name] = t
	end
end
z.emit = function(name, data)
	table.insert(events, { name = name, action = type(data) == "table" and data.action or nil })
	if #events > 200 then
		table.remove(events, 1)
	end
end

-- A stand-in shaper: Boot.fonts hands zeron.measure_text to engine/text.
z.measure_text = function(s, o)
	return #s * (o.size or 14) * 0.55, (o.line_height or (o.size or 14) * 1.2)
end
local ENGINE = "../build/design-lab/engine/"
local Service = require("../build/design-lab/service")
local Designs = require(ENGINE .. "designs")
local Images = require(ENGINE .. "images")
assert(served.review_http, "lane 28's review_http is not served")
assert(served.ws_state, "lane 29's ws_state is not served")

-- The private fixture: nothing here comes from a real workspace.
local PNG = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFklEQVR4nGP8z8Dwn4GBgYGJAQoAAA4tAQP5ZOBBAAAAAElFTkSuQmCC"
local img = Images.put(PNG)
local fixture = Designs.create("Checkout fixture", {
	version = "1.0",
	children = {
		{ id = "home", name = "Home", type = "frame", x = 0, y = 0, width = 390, height = 500, fill = "#f4f4f5",
			children = {
				{ id = "hero", name = "Hero", type = "frame", x = 20, y = 20, width = 350, height = 200,
					fill = { { type = "image", url = "media:" .. img.key, mode = "cover" } } },
				{ id = "title", name = "Title", type = "text", x = 20, y = 240, content = "Published title", fontSize = 28, fill = "#18181b" },
			} },
		{ id = "done", name = "Done", type = "frame", x = 500, y = 0, width = 390, height = 300, fill = "#ffffff" },
	},
})
-- Linked as an import links it (the workspace lists linked pictures).
Images.link(fixture.did, "media:" .. img.key, img.key)

-- Test-only calls that stand in for the Lab window reading its own state.
local own = {
	fixture = function()
		return { did = fixture.did }
	end,
	draft = function(args)
		local d = Designs.get(args.did)
		local names = {}
		for _, root in d.doc.children do
			for _, n in root.children or {} do
				names[n.id] = n.name
				if n.content then
					names[n.id .. ".content"] = n.content
				end
			end
		end
		return { version = d.version, names = names }
	end,
	events = function()
		return { events = events }
	end,
}

local function unhex(h: string): string
	return (string.gsub(h, "%x%x", function(c)
		return string.char(tonumber(c, 16) :: number)
	end))
end

local M = {}
M.service = Service
M.served = served
M.tools = tools
M.did = fixture.did
M.events = events

function M.h(hex: string)
	local ok, reply = pcall(function()
		local req = S.json.decode(unhex(hex))
		local fn = own[req.m] or served[req.m]
		if not fn then
			error("unknown_method: " .. tostring(req.m), 0)
		end
		return fn(if type(req.args) == "table" then req.args else {})
	end)
	local out = if ok then { ok = true, value = if reply == nil then S.json.null or {} else reply } else { ok = false, message = tostring(reply) }
	print("@@" .. S.json.encode(out))
end

print("@@ready")
return M
