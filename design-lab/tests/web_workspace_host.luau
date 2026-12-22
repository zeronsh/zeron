--!nonstrict
-- The plugin side of web_workspace_e2e.py --host: the assembled Design Lab
-- service (service.luau with every engine extension, lanes 28 and 29) on the
-- in-memory zeron of review_support, with one synthetic Design. No engine,
-- no profile, no account: a `luau` REPL on a pipe.
--   B = require("./tests/web_workspace_host")   prints "@@ready"
--   B.h("<hex of {m, args}>")                    prints "@@<json reply>"
-- The reply has the shape of CALL_PLUGIN_SERVICE: {ok, value} or {ok=false,
-- message}. Needs build/design-lab/zeron.luau replaced by
--   return function() return require("../../tests/review_support").zeron end
-- in a private copy of the assembly (the harness does it).
-- After lane 28's tests/review_host_bridge.luau.

local S = require("./review_support")
local Steps = require("./workspace_db")
local z = S.zeron
Steps.wrap(z)
S.use("lab")

-- SQLite upserts the fake db lacks, as review_share's store sends them.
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
z.serve = function(name, fn)
	served[name] = fn
end
z.tool = function() end
z.emit = function() end
z.measure_text = function(s, o)
	return #s * (o.size or 14) * 0.55, (o.line_height or (o.size or 14) * 1.2)
end

local ENGINE = "../build/design-lab/engine/"
require("../build/design-lab/service")
local Designs = require(ENGINE .. "designs")
local Edit = require(ENGINE .. "edit")
local Ops = require(ENGINE .. "ops")
assert(served.review_http, "lane 28's review_http is not served")
assert(served.ws_open, "lane 29's ws_open is not served")

-- The synthetic Design: nothing here comes from a real workspace.
local fixture = Designs.create("Checkout", {
	version = "1.0",
	children = {
		{ id = "screen", name = "Checkout", type = "frame", x = 0, y = 0, width = 480, height = 340, fill = "#FFFFFF",
			children = {
				{ id = "card", name = "Card", type = "frame", x = 24, y = 24, width = 200, height = 120, fill = "#2563EB", cornerRadius = 16 },
				{ id = "row", name = "Row", type = "frame", x = 24, y = 180, layout = "horizontal", gap = 10,
					children = {
						{ id = "a", name = "A", type = "rectangle", width = 60, height = 40, fill = "#16A34A" },
						{ id = "b", name = "B", type = "rectangle", width = 60, height = 40, fill = "#F59E0B" },
					} },
				{ id = "title", name = "Title", type = "text", x = 250, y = 40, content = "Draft total 4242", fontSize = 28, fill = "#111111" },
			} },
	},
})

-- Stand-ins for what an agent and the Lab window do outside the browser.
local own = {
	fixture = function()
		return { did = fixture.did, ids = { Card = "card", Row = "row", A = "a", B = "b", Title = "title" } }
	end,
	-- An agent's write, as design_execute's Update makes it: one commit, no lease.
	agent_update = function(args)
		local d = Designs.get(args.did)
		local draft = Edit.draft(d)
		Ops.run(draft, { { op = "update", id = args.id, props = args.props } })
		draft:finish()
		Designs.commit(d, "Agent edit", "agent")
		return { version = d.version }
	end,
}

local function unhex(h: string): string
	return (string.gsub(h, "%x%x", function(c)
		return string.char(tonumber(c, 16) :: number)
	end))
end

local M = {}
M.served = served
M.own = own
M.did = fixture.did
M.json = S.json
function M.h(hex: string)
	local ok, reply = pcall(function()
		local req = S.json.decode(unhex(hex))
		local fn = own[req.m] or served[req.m]
		if not fn then
			error("unknown_method: " .. tostring(req.m), 0)
		end
		return fn(if type(req.args) == "table" then req.args else {})
	end)
	local out = if ok then { ok = true, value = if reply == nil then {} else reply } else { ok = false, message = tostring(reply) }
	print("@@" .. S.json.encode(out))
end

print("@@ready")
return M
