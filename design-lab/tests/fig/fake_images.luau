--!nocheck
-- In-memory stand-in for engine/images.luau (zeron.db) used by service_test.
-- missing() is the real rule: image urls that aren't http(s) and have no link.
local M = {}

local pictures, links, serial = {}, {}, 0

function M.put(base64)
	if type(base64) ~= "string" or base64 == "" then
		error("bad_params: no picture data", 0)
	end
	-- like the real one: only PNG, JPEG, WebP and GIF are kept (the head, sniffed)
	local head = string.sub(base64, 1, 16)
	local mime = if head:sub(1, 4) == "iVBO" then "image/png"
		elseif head:sub(1, 4) == "/9j/" then "image/jpeg"
		elseif head:sub(1, 4) == "R0lG" then "image/gif"
		elseif head:sub(1, 4) == "UklG" then "image/webp"
		else nil
	if not mime then
		error("bad_params: that isn't a PNG, JPEG, WebP or GIF", 0)
	end
	serial += 1
	local key = "k" .. serial
	pictures[key] = base64
	return { key = key, mime = mime, w = 4, h = 4 }
end

function M.get(key)
	return pictures[key]
end

function M.link(did, url, key)
	links[did] = links[did] or {}
	links[did][url] = key
end

function M.links(did)
	local out = {}
	for url, key in links[did] or {} do
		out[url] = "img:" .. key
	end
	return out
end

function M.missing(doc, have)
	local out, seen = {}, {}
	local function visit(v)
		if type(v) == "table" then
			if v.type == "image" and type(v.url) == "string" then
				local url = v.url
				if not string.match(string.lower(url), "^https?://") and not have[url] and not seen[url] then
					seen[url] = true
					table.insert(out, url)
				end
			end
			for _, x in v do
				if type(x) == "table" then
					visit(x)
				end
			end
		end
	end
	visit(doc.children)
	table.sort(out)
	return out
end

M._pictures = pictures
return M
