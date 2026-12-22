--!nonstrict
-- Prints one JSON line of real engine/review_share.luau output (state,
-- frame and asset of a published revision) for review_web_e2e.cjs, which
-- drives the browser page against it. Run after applying lane 28:
--   luau design-lab/tests/review_web_fixture.luau > fixture.json

local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Images = require(ENGINE .. "images")
local Comments = require(ENGINE .. "comments")
local Files = require(ENGINE .. "files")
local Export = require(ENGINE .. "export")
local Share = require(ENGINE .. "review_share")
local Web = require(ENGINE .. "review_web")
require(ENGINE .. "text").use(function(s, o)
	return #s * (o.size or 14) * 0.55, (o.line_height or (o.size or 14) * 1.2)
end)

local zeron = S.zeron
Designs.init(zeron)
Images.init(zeron)
Comments.init(zeron)
-- lane 27's visibility hook with nothing internal (without it no thread is shown)
Comments.internal_ids = function(_did)
	return {}
end
S.Designs = Designs
S.use("A")

local kv, blobs = {}, {}
local d
Share.bind({
	store = {
		get = function(k) return kv[k] and S.json.decode(kv[k]) end,
		set = function(k, v) kv[k] = S.json.encode(v) end,
		del = function(k) kv[k] = nil end,
		blob_has = function(h) return blobs[h] ~= nil end,
		blob_put = function(h, mime, data, size) blobs[h] = { mime = mime, data = data, size = size } end,
		blob_get = function(h) return blobs[h] end,
	},
	json = S.json, sha256 = Images.sha256, decode64 = Images.decode64,
	held = function() return d end,
	exclusive = function(_, fn, ...) return fn(...) end,
	comments = Comments, write = Files.write,
	read = function(text) return (Files.read(zeron, text)) end,
	html = function(doc, ids) return Export.html(doc, ids, { scaffold = true, css = "css" }) end,
	links = function(x) return Images.links(x.did) end,
	image = function(key) return Images.get(key) end,
	shell = Web,
})

-- a real 2x2 PNG so the browser can decode it
local PNG = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFklEQVR4nGP8z8Dwn4GBgYGJAQoAAA4tAQP5ZOBBAAAAAElFTkSuQmCC"
local img = Images.put(PNG)
d = Designs.create("Checkout", {
	version = "1.0",
	children = {
		{ id = "home", name = "Home", type = "frame", x = 0, y = 0, width = 390, height = 500, fill = "#f4f4f5",
			children = {
				{ id = "hero", name = "Hero", type = "frame", x = 20, y = 20, width = 350, height = 200,
					fill = { { type = "image", url = "media:" .. img.key, mode = "cover" } } },
				{ id = "title", name = "Title", type = "text", x = 20, y = 240, content = "Checkout", fontSize = 28, fill = "#18181b" },
			} },
		{ id = "done", name = "Done", type = "frame", x = 500, y = 0, width = 390, height = 300, fill = "#ffffff" },
	},
})

local function http(method, path, auth, body)
	return Share.http({ method = method, path = path, auth = auth, body = body and S.json.encode(body),
		entropy = string.rep("5a", 32), origin = "http://127.0.0.1:1" })
end
http("GET", "/__ping")
local pub = Share.publish(d.did)
local link = Share.link_create(d.did, { kind = "anyone", rights = { comment = true } })
local session = S.json.decode(http("POST", "/r/" .. pub.sid .. "/api/exchange", nil, { k = link.token }).body).session
local state = S.json.decode(http("GET", "/r/" .. pub.sid .. "/api/state", session).body)
local frames = {}
for _, s in state.screens do
	local r = Share.http({ method = "GET", path = "/r/" .. pub.sid .. "/api/frame", query = "rev=1&screen=" .. s.id, auth = session })
	frames[s.id] = S.json.decode(r.body)
end
local h = frames.home.assets[1]
local asset = Share.http({ method = "GET", path = "/r/" .. pub.sid .. "/api/asset", query = "h=" .. h, auth = session })
print(S.json.encode({
	sid = pub.sid, state = state, frames = frames,
	asset = { h = h, mime = asset.headers["content-type"], data = asset.body },
	page = Web.page(), js = Web.js, css = Web.css,
	pageCsp = http("GET", "/r/" .. pub.sid).headers["content-security-policy"],
}))
