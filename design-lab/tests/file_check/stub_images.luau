--!nonstrict
-- Test stand-in for engine/images.luau, on the stub database's tables.
local Designs = require("./designs")
local Deps = require("./design_file_deps")
local M = {}
M.GIF = "gif:"
local store: { [string]: any } = {}
M.store = store

-- Hex SHA-256 of text, as images.luau gives it to script_previews.
function M.sha256(text: string): string
	return Deps.sha256(text)
end

function M.put(base64: string): any
	local key = "p1-" .. Deps.sha256(base64):sub(1, 24)
	local mime = if base64:sub(1, 4) == "R0lG" then "image/gif" elseif base64:sub(1, 4) == "/9j/" then "image/jpeg" else "image/png"
	store[key] = { key = key, mime = mime, w = 1, h = 1, size = #base64, base64 = base64 }
	return store[key]
end

function M.get(key: string): any?
	return store[key]
end

function M.link(did: string, url: string, key: string)
	Designs.sql.exec("CREATE TABLE IF NOT EXISTS image_links (did TEXT, url TEXT, key TEXT)")
	Designs.sql.exec("INSERT OR REPLACE INTO image_links (did, url, key) VALUES (?, ?, ?)", { did, url, key })
end

function M.links(did: string): { [string]: any }
	Designs.sql.exec("CREATE TABLE IF NOT EXISTS image_links (did TEXT, url TEXT, key TEXT)")
	local out = {}
	for _, r in Designs.sql.query("SELECT url, key FROM image_links WHERE did = ?", { did }) do
		out[r.url] = "img:" .. r.key
	end
	return out
end

function M.missing(doc: any, links: { [string]: string }): { string }
	local out, seen = {}, {}
	local function visit(v)
		if type(v) == "table" then
			if v.type == "image" and type(v.url) == "string" then
				local url = v.url
				if url ~= "" and not url:lower():match("^https?://") and not links[url] and not seen[url] then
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

return M
