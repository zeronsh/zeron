local SavedNames = require("./saved_names")
-- A design file and its relative assets. No path is ever opened by the service.
local Designs = require("./designs")
local Images = require("./images")
local Objects = require("./script_previews")
local Files = require("./files")
local DesignFile = require("./design_file")
local sql = Designs.sql
local M = {}

local function schema()
	sql.exec(("CREATE TABLE IF NOT EXISTS " .. SavedNames.PROJECTS_TABLE .. " (did TEXT PRIMARY KEY, original TEXT, sources TEXT)"))
end

function M.forget(did)
	schema()
	sql.exec(("DELETE FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { did })
end

local function safe(url)
	if type(url) ~= "string" then
		return
	end
	local name = url:gsub("^%./", "")
	if
		name == ""
		or #name > 512
		or name:find("[:\\%c]")
		or name:find("//", 1, true)
		or name:sub(1, 1) == "/"
		or name:sub(-1) == "/"
		or ("/" .. name):find("/.", 1, true)
	then
		return
	end
	return name
end

local function walk(node, visit)
	if type(node) ~= "table" then
		return
	end
	local field = if node.type == "script"
		then "scriptUri"
		elseif node.type == "image" or node.type == "shader" then "url"
		else nil
	if field and type(node[field]) == "string" then
		visit(node, field, node[field])
	end
	for _, child in node do
		walk(child, visit)
	end
end

function M.import(z, args, doc, shader, bind)
	local files, refs, keys = {}, {}, {}
	walk(doc, function(node, _, url)
		refs[url] = node.type
	end)
	for _, item in args.assets or {} do
		local path = safe(item.url)
		if not path or not refs[item.url] then
			continue
		end
		if refs[item.url] == "image" and type(item.key) == "string" and Images.get(item.key) then
			keys[item.url] = item.key
		elseif
			type(item.data) == "string"
			and #item.data <= 1048576
			and (
				(refs[item.url] == "script" and path:match("^scripts/[^/]+%.js$"))
				or (refs[item.url] == "shader" and path:match("^shaders/[^/]+%.glsl$"))
			)
		then
			files[item.url] = item.data
		end
	end
	local design, warnings = DesignFile.fromDesignFile(doc, { shader = shader, preview = Objects.previews(files) })
	assert(design, warnings[1] or "Invalid design file")
	schema()
	local d = Designs.create(args.name or "Imported design", design)
	local ok, result = pcall(function()
		-- The original spelling, precision and empty JSON containers survive
		-- an unchanged file. Any document edit uses the actual converted scene.
		local original = if args.format == SavedNames.KEY
				and doc.children
				and not doc[1]
				and tostring(doc.version):match("^2%.")
			then args.text
			else ""
		sql.exec(
			("INSERT INTO " .. SavedNames.PROJECTS_TABLE .. " (did,original,sources) VALUES (?,?,?)"),
			{ d.did, original, z.json.encode(files) }
		)
		for url, key in keys do
			Images.link(d.did, url, key)
		end
		local links = bind(d)
		local missing = Images.missing(d.doc, links)
		return { did = d.did, name = d.name, version = d.version, warnings = warnings, images = if #missing > 0
			then missing
			else nil }
	end)
	if not ok then
		M.forget(d.did)
		Designs.delete(d.did)
		error(result, 0)
	end
	return result
end

function M.export(z, d, archive, packedShader)
	schema()
	local row = sql.query(("SELECT original,sources FROM " .. SavedNames.PROJECTS_TABLE .. " WHERE did = ?"), { d.did })[1]
	local original = if row and d.version == 0 and row.original ~= "" then row.original else nil
	if original and not archive then
		return { text = original, name = d.name, warnings = {} }
	end
	local data, warnings = DesignFile.toDesignFile(d.doc)
	assert(data, warnings[1] or "Could not convert this document")
	local sources = if row then z.json.decode(row.sources) else {}
	local links = Images.links(d.did)
	local files, seen, missing = {}, {}, {}
	local rewritten = false
	local packed = {}
	local reserved = {}
	walk(data, function(_, _, url)
		local path = safe(url)
		if path then reserved[path] = true end
	end)
	walk(data, function(node, field, url)
		if url:match("^https?://") then
			return
		end
		local path = safe(url)
		local file
		if node.type == "image" then
			local key = (links[url] or ""):match("^img:(.+)$")
			if key then
				if not path and archive and url:match("^media:") then
					local img = Images.get(key)
					if img and key:match("^[%w%-]+$") then
						path = "images/" .. key .. "." .. img.mime:match("^image/(%w+)$")
						node[field] = path
						rewritten = true
					end
				end
				if path then
					file = { name = path, key = key }
				end
			end
		elseif path and sources[url] then
			file = { name = path, text = sources[url] }
		elseif archive and node.type == "shader" and path and packedShader and not original then
			file = packed[url]
			if not file then
				local text, id = packedShader(url)
				if text and id:match("^[%w%-]+$") then
					local name = "shaders/" .. id .. ".glsl"
					if not reserved[name] then
						file = { name = name, text = text }
						packed[url] = file
						reserved[name] = true
					end
				end
			end
			if file then
				path = file.name
				node[field] = path
				rewritten = true
			end
		end
		if file and not seen[path] then
			seen[path] = true
			table.insert(files, file)
		elseif not file then
			missing[url] = true
		end
	end)
	local count = 0
	for _ in missing do
		count += 1
	end
	if count > 0 then
		table.insert(warnings, `{count} linked assets unavailable. Original references retained.`)
	end
	return {
		text = if original and not rewritten then original else Files.write(data),
		warnings = warnings,
		name = d.name,
		assets = if archive then files else nil,
	}
end
return M
