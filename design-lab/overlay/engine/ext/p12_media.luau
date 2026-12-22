--!nonstrict
-- Lane 12, service side: media and clipboard calls for the window.
--   p12_media     { did, url }        -> { key, mime, w, h } of a fill's stored picture
--   p12_copy      { did, ids, clip? } -> { text = the file format node JSON, clip? = Lab clip JSON }
--   p12_svg       { svg, name? }      -> { node, w, h, warnings } editable layers of an SVG
-- The pixels themselves still come from `image_get`; pictures are stored with
-- `image_put` and layers placed with an ordinary `edit` (one undo step).

local M = { id = "12-media" }
local zeron: any = nil

local MAX_SVG = 8 * 1024 * 1024
local MAX_JSON = 8 * 1024 * 1024

-- the format's own key order for the first keys of a node, the rest sorted.
local FIRST = { "type", "id", "name", "x", "y", "width", "height" }
local RANK = {}
for i, k in FIRST do
	RANK[k] = i
end

local function is_array(t: any): boolean
	local n = #t
	if n == 0 then
		return next(t) == nil
	end
	local count = 0
	for k in t do
		if type(k) ~= "number" then
			return false
		end
		count += 1
	end
	return count == n
end

-- Deterministic pretty JSON (2 spaces, as the format's Copy as JSON), strings
-- escaped per RFC 8259. Functions and userdata are left out.
function M.json(v: any, indent: string?): string
	local out = {}
	local function esc(s: string): string
		s = string.gsub(s, '[%c"\\]', function(ch: string): string
			if ch == '"' then
				return '\\"'
			elseif ch == "\\" then
				return "\\\\"
			elseif ch == "\n" then
				return "\\n"
			elseif ch == "\r" then
				return "\\r"
			elseif ch == "\t" then
				return "\\t"
			end
			return string.format("\\u%04x", string.byte(ch))
		end)
		return '"' .. s .. '"'
	end
	local function num(n: number): string
		if n ~= n or n == math.huge or n == -math.huge then
			return "null"
		end
		if n == math.floor(n) and math.abs(n) < 1e15 then
			return string.format("%d", n)
		end
		local s = string.format("%.10g", n)
		return s
	end
	local function walk(x: any, pad: string)
		local t = type(x)
		if t == "string" then
			table.insert(out, esc(x))
		elseif t == "number" then
			table.insert(out, num(x))
		elseif t == "boolean" then
			table.insert(out, if x then "true" else "false")
		elseif t == "table" then
			local inner = pad .. (indent or "  ")
			if is_array(x) then
				if #x == 0 then
					table.insert(out, "[]")
					return
				end
				table.insert(out, "[\n")
				for i, e in x do
					table.insert(out, inner)
					walk(e, inner)
					table.insert(out, if i < #x then ",\n" else "\n")
				end
				table.insert(out, pad .. "]")
			else
				local keys = {}
				for k, e in x do
					if type(k) == "string" and type(e) ~= "function" and type(e) ~= "userdata" then
						table.insert(keys, k)
					end
				end
				table.sort(keys, function(a: string, b: string): boolean
					local ra, rb = RANK[a] or 99, RANK[b] or 99
					if ra ~= rb then
						return ra < rb
					end
					return a < b
				end)
				if #keys == 0 then
					table.insert(out, "{}")
					return
				end
				table.insert(out, "{\n")
				for i, k in keys do
					table.insert(out, inner .. esc(k) .. ": ")
					walk(x[k], inner)
					table.insert(out, if i < #keys then ",\n" else "\n")
				end
				table.insert(out, pad .. "}")
			end
		else
			table.insert(out, "null")
		end
	end
	walk(v, "")
	return table.concat(out)
end

-- The stored picture a fill url names in a Design: "media:<key>" directly,
-- else the Design's image links.
function M.media(Images: any, did: string?, url: string): any?
	local key = string.match(url, "^media:([%w%-_]+)$") or string.match(url, "^img:([%w%-_]+)$")
	if not key and did then
		local link = Images.links(did)[url]
		key = if type(link) == "string" then string.match(link, "^img:(.+)$") else nil
	end
	if not key then
		return nil
	end
	Images.links(did or "") -- (creates the tables on a fresh profile)
	local r = zeron.db.query("SELECT key, mime, w, h, size FROM images WHERE key = ?", { key }):await()[1]
	if not r then
		return nil
	end
	return { key = r.key, mime = r.mime, w = r.w, h = r.h, size = r.size }
end

-- The design file JSON of nodes (one object for one node, else an array), as the format's
-- Copy as JSON writes it.
function M.design_file_json(DesignFile: any, nodes: { any }, tokens: any?): (string?, { string })
	local design = { version = "1.0", children = nodes, tokens = tokens }
	local roots, warnings = DesignFile.toDesignFile(design, { form = "example", vuMeta = false })
	if type(roots) ~= "table" then
		return nil, warnings or { "the file format conversion failed" }
	end
	local value = if #roots == 1 then roots[1] else roots
	return M.json(value), warnings or {}
end

-- A Lab clip another window put on the system clipboard (its text under the clip type), read
-- here because the window SDK has no JSON decoder: bounded in size and node count, checked
-- field by field, and handed back clean for one paste edit. (clip, nil) or (nil, why).
M.MAX_CLIP = 16 * 1024 * 1024
M.MAX_CLIP_NODES = 5000
function M.read_clip(decode: (string) -> any, text: any): (any?, string?)
	if type(text) ~= "string" or text == "" then
		return nil, "nothing copied"
	end
	if #text > M.MAX_CLIP then
		return nil, "the copied layers are too large to paste"
	end
	local ok, clip = pcall(decode, text)
	if not ok or type(clip) ~= "table" or clip.zeronDesignClip ~= 1 then
		return nil, "the copied layers couldn't be read"
	end
	local function list_of_nodes(v: any): { any }?
		if type(v) ~= "table" or #v == 0 or #v > M.MAX_CLIP_NODES then
			return nil
		end
		for i, n in v do
			if type(i) ~= "number" or type(n) ~= "table" or type(n.type) ~= "string" then
				return nil
			end
		end
		return v
	end
	local nodes = list_of_nodes(clip.nodes)
	if not nodes then
		return nil, "the copied layers couldn't be read"
	end
	local detached = if clip.detached == nil then nodes else list_of_nodes(clip.detached)
	if not detached or #detached ~= #nodes then
		return nil, "the copied layers couldn't be read"
	end
	local boxes = {}
	if type(clip.boxes) == "table" then
		for i = 1, #nodes do
			local b = clip.boxes[i]
			if b ~= nil then
				if type(b) ~= "table" or #b ~= 4 then
					return nil, "the copied layers couldn't be read"
				end
				for k = 1, 4 do
					local v = b[k]
					if type(v) ~= "number" or v ~= v or v == math.huge or v == -math.huge then
						return nil, "the copied layers couldn't be read"
					end
				end
				boxes[i] = { b[1], b[2], b[3], b[4] }
			end
		end
	elseif clip.boxes ~= nil then
		return nil, "the copied layers couldn't be read"
	end
	local tokens = if type(clip.tokens) == "table" then clip.tokens else {}
	return {
		zeronDesignClip = 1,
		source = if type(clip.source) == "string" then clip.source else nil,
		nodes = nodes,
		detached = detached,
		boxes = boxes,
		tokens = tokens,
	}, nil
end

function M.install(env: any)
	zeron = env.zeron
	local Images = require("../images")
	local Edit = require("../edit")
	local Ops = require("../ops")
	local U = require("../util")
	local serve, held = env.serve, env.held

	env.serve("p12_media", function(args: any)
		if type(args) ~= "table" or type(args.url) ~= "string" or args.url == "" then
			error("bad_params: p12_media needs a url", 0)
		end
		local did = if type(args.did) == "string" then held(args.did).did else nil
		return M.media(Images, did, args.url) or { missing = true }
	end)

	serve("p12_copy", function(args: any)
		if type(args) ~= "table" or type(args.did) ~= "string" or type(args.ids) ~= "table" or #args.ids == 0 then
			error("bad_params: p12_copy needs did and ids", 0)
		end
		local d = held(args.did)
		local draft = Edit.draft(d)
		local nodes = {}
		for _, id in args.ids do
			if type(id) ~= "string" then
				continue
			end
			local node
			if string.find(id, "/", 1, true) then
				local r = draft:resolved_find(id)
				node = r and Edit.clean_resolved(r)
			else
				local f = draft:find(id)
				node = f and U.deep_copy(f.node)
			end
			if node then
				table.insert(nodes, node)
			end
		end
		if #nodes == 0 then
			error("not_found: nothing to copy", 0)
		end
		local text, warnings = M.design_file_json(require("../design_file"), nodes, d.doc.tokens)
		if not text then
			error("bad_params: " .. tostring(warnings[1]), 0)
		end
		if #text > MAX_JSON then
			error("bad_params: the selection is too large to copy as JSON", 0)
		end
		local out: any = { text = text, count = #nodes, warnings = if #warnings > 0 then warnings else nil }
		if args.clip == true then
			local ok, clip = pcall(Ops.clip, draft, args.ids)
			if ok then
				out.clip = zeron.json.encode(clip)
			end
		end
		return out
	end, true)

	serve("p12_clip", function(args: any)
		if type(args) ~= "table" or type(args.did) ~= "string" then
			error("bad_params: p12_clip needs did and text", 0)
		end
		held(args.did)
		local clip, why = M.read_clip(zeron.json.decode, args.text)
		if not clip then
			error("bad_params: " .. tostring(why), 0)
		end
		return { clip = clip }
	end, true)

	serve("p12_svg", function(args: any)
		if type(args) ~= "table" or type(args.svg) ~= "string" then
			error("bad_params: p12_svg needs svg markup", 0)
		end
		if #args.svg > MAX_SVG then
			error("bad_params: an SVG is at most 8 MB", 0)
		end
		local doc, warnings = require("../svg").fromSvg(args.svg, {})
		local node = doc and doc.children and doc.children[1]
		if type(node) ~= "table" then
			error("bad_params: " .. tostring(warnings[1] or "the SVG has nothing to draw"), 0)
		end
		if type(args.name) == "string" and args.name ~= "" then
			node.name = string.sub(args.name, 1, 120)
		end
		return { node = node, w = tonumber(node.width) or 100, h = tonumber(node.height) or 100, warnings = warnings }
	end)
end

return M
