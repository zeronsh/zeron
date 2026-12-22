--!nonstrict
local SavedNames = require("../saved_names")
-- Lane 15: project GLSL shaders, service side (reports/15.md).
-- Calls for the inspector (tab/ext/p15_shaders.luau) and the agent tool
-- design_shader. Every document change goes through the ordinary edit path:
-- one undo step, a new version, a `changed` event.
local Shader = require("../lab_shader")

local M = { id = "15-shaders" }

local catalog_index
local function catalog(): { [string]: any }
	if not catalog_index then
		catalog_index = {}
		local ok, rows = pcall(function() return require("../../catalog") end)
		for _, row in (if ok and type(rows) == "table" then rows else {}) do
			if row.kind == "shader" then
				catalog_index[row.id] = row
			end
		end
	end
	return catalog_index
end

-- A library shader's GLSL, read from the packed catalogue only.
local function library_source(id: string): (string?, any)
	local row = catalog()[id]
	if not row or type(row.body) ~= "string" or not string.match(row.body, "^[%w_]+$") then
		return nil
	end
	local ok, text = pcall(function() return require("../pack/" .. row.body) end)
	return if ok and type(text) == "string" then text else nil, row
end

local function library_id(p: any): string?
	if type(p) ~= "table" then return nil end
	local url = if type(p[SavedNames.KEY]) == "table" and type(p[SavedNames.KEY].as) == "string" then p[SavedNames.KEY].as else p.url
	return type(url) == "string" and (string.match(url, "^lab:(shader/[%w_%-]+)$") or string.match(url, "^lab:(preset/[%w_%-]+)$")) or nil
end

local function list(v: any): { any }
	if type(v) ~= "table" then return {} end
	if v[1] == nil and next(v) ~= nil then return { v } end
	return v
end

-- What the inspector shows for a uniform list: kinds, labels, ranges, defaults.
local function described(meta: any): { any }
	local out = {}
	for _, u in (meta and meta.uniforms) or {} do
		table.insert(out, {
			name = u.name, kind = u.kind, glsl = u.glsl, label = u.label, min = u.min, max = u.max,
			default = u.default, alpha = u.alpha, dims = u.dims, integer = u.integer, fixed = u.fixed,
		})
	end
	return out
end

-- A layer's shader paints and effects as the inspector edits them.
local function layers_of(node: any): { any }
	local out = {}
	for i, p in list(node.fill) do
		local key = Shader.key_of_fill(p)
		local lib = not key and library_id(p)
		if key or lib then
			local shader = type(p[SavedNames.KEY]) == "table" and p[SavedNames.KEY].shader or {}
			local row = { where = "fill", index = i, key = key, library = lib, enabled = p.enabled ~= false,
				path = type(shader.url) == "string" and shader.url or nil,
				values = type(shader.uniforms) == "table" and shader.uniforms or {},
				time = type(p[SavedNames.KEY]) == "table" and p[SavedNames.KEY].labTime or nil }
			local meta
			if key then
				meta = Shader.meta(key)
				row.missing = meta == nil
			else
				local id = string.gsub(lib :: string, "^preset/(.+)%-%d+$", "shader/%1")
				local src = library_source(id)
				meta = src and Shader.parse(src)
				row.title = (catalog()[id] or {}).title
			end
			row.uniforms = described(meta)
			row.errors = meta and meta.errors or {}
			table.insert(out, row)
		end
	end
	local head = false
	for i, e in list(node.effect) do
		if type(e) == "table" and e.type == "shader" then
			local meta = if type(e.labKey) == "string" then Shader.meta(e.labKey) else nil
			-- (the first live shader effect holds the stack's still and time)
			local first = not head and type(e.labKey) == "string" and e.enabled ~= false
			head = head or first
			table.insert(out, { where = "effect", index = i, key = e.labKey, path = e.url, enabled = e.enabled ~= false,
				time = e.labTime, head = first or nil,
				values = type(e.uniforms) == "table" and e.uniforms or {}, uniforms = described(meta),
				errors = meta and meta.errors or {}, missing = meta == nil })
		end
	end
	return out
end

-- Custom keys and library shaders anywhere in a document.
local function used_in(doc: any): { any }
	local seen, out = {}, {}
	local function add(kind: string, id: string, path: any)
		if seen[id] or #out >= 40 then return end
		seen[id] = true
		local name = if kind == "custom" then Shader.name_of(path, nil) else ((catalog()[id] or {}).title or id)
		table.insert(out, { kind = kind, id = id, name = name, path = path })
	end
	local function walk(n: any, depth: number)
		if type(n) ~= "table" or depth > 200 then return end
		local key = Shader.key_of_fill(n)
		if key then
			add("custom", key, type(n[SavedNames.KEY]) == "table" and type(n[SavedNames.KEY].shader) == "table" and n[SavedNames.KEY].shader.url or nil)
		elseif n.type == "shader" and type(n.labKey) == "string" then
			add("custom", n.labKey, n.url)
		else
			local lib = library_id(n)
			if lib and string.match(lib, "^shader/") then add("library", lib) end
		end
		for _, c in n do
			if type(c) == "table" then walk(c, depth + 1) end
		end
	end
	walk(doc, 0)
	return out
end

-- Pictures a sampler can take: the Design's linked images (not Lab posters).
local function pictures(Images: any, did: string): { any }
	local out = {}
	for url, src in Images.links(did) do
		if type(url) == "string" and type(src) == "string" and not string.match(url, "^lab:") and string.sub(url, 1, 1) ~= "\0" then
			local key = string.match(src, "^img:(.+)$")
			if key and #out < 48 then
				table.insert(out, { url = url, key = key, name = string.match(url, "([^/]+)$") or url })
			end
		end
	end
	table.sort(out, function(a, b) return a.name < b.name end)
	return out
end

function M.install(env)
	local z, serve = env.zeron, env.serve
	local Designs = require("../designs")
	local Images = require("../images")
	local Edit = require("../edit")
	local Ops = require("../ops")

	local function did_of(args: any): string
		assert(type(args) == "table" and type(args.did) == "string", "bad_params: needs a did")
		return args.did
	end
	local function node_of(d: any, id: any): any
		assert(type(id) == "string", "bad_params: needs a layer id")
		local f = Edit.draft(d):find(id)
		assert(f and f.node, "not_found: no layer " .. id)
		return f.node
	end

	serve("shader_check", function(args)
		local parsed = Shader.parse(type(args) == "table" and args.source or nil)
		return { uniforms = described(parsed), errors = parsed.errors }
	end)

	serve("shader_store", function(args)
		assert(type(args) == "table" and type(args.source) == "string", "bad_params: needs source")
		local key, parsed = Shader.put(args.source, args.name)
		if not key then
			return { errors = parsed.errors }
		end
		return { key = key, uniforms = described(parsed), errors = {}, path = Shader.path_of(args.name or Shader.name_of(nil, args.source)) }
	end)

	serve("shader_source", function(args)
		local key = type(args) == "table" and args.key
		local src = Shader.get(key)
		if src then return { source = src } end
		local id = type(args) == "table" and args.library
		if type(id) == "string" then
			local text, row = library_source(id)
			if text then return { source = text, name = row and row.title } end
		end
		return { error = "Shader source unavailable" }
	end)

	-- A library shader's source stored as a project shader (to edit it, or
	-- to turn a library fill into an effect).
	serve("shader_from_library", function(args)
		local id = type(args) == "table" and args.id
		assert(type(id) == "string", "bad_params: needs a library id")
		id = string.gsub(id, "^preset/(.+)%-%d+$", "shader/%1")
		local text, row = library_source(id)
		assert(text, "not_found: no library shader " .. id)
		local key, parsed = Shader.put(text, string.match(id, "[^/]+$"))
		if not key then
			return { errors = parsed.errors, error = "This library shader uses features project shaders do not support" }
		end
		return { key = key, path = Shader.path_of(string.match(id, "[^/]+$")), name = row and row.title, uniforms = described(parsed) }
	end)

	serve("shader_info", function(args)
		local did = did_of(args)
		local d = env.held(did)
		local node = node_of(d, args.id)
		return {
			version = d.version, layers = layers_of(node), used = used_in(d.doc), pictures = pictures(Images, did),
			kind = node.type, fill = node.fill, effect = node.effect,
			image = (function()
				for _, p in list(node.fill) do
					if type(p) == "table" and p.type == "image" and type(p.url) == "string" and not string.match(p.url, "^lab:") then
						return true
					end
				end
				return false
			end)(),
		}
	end)

	-- A still for a custom layer: stored, linked under a url of its own (an
	-- undo restores the previous url and with it the previous still). The
	-- url ends in a signature of the live id it was drawn for (`id`), which
	-- the scene compares to tell an out-of-date still.
	serve("shader_still", function(args)
		local did = did_of(args)
		env.held(did)
		local key = args.key
		assert(type(key) == "string" and string.match(key, "^%x+$") and Shader.get(key), "bad_params: unknown shader")
		assert(type(args.base64) == "string" and #args.base64 <= 4000000, "bad_params: needs a still")
		local img = Images.put(args.base64)
		local url = "lab:custom/" .. key .. "." .. string.sub(string.gsub(img.key, "[^%w]", ""), 1, 12)
		if type(args.id) == "string" and #args.id <= 8000 then
			url ..= "-" .. Shader.still_sig(args.id)
		end
		Images.link(did, url, img.key)
		return { url = url, key = img.key }
	end)

	serve("shader_library_fill", function(args)
		local id = type(args) == "table" and args.id
		assert(type(id) == "string" and string.match(id, "^shader/[%w_%-]+$"), "bad_params: needs a library shader id")
		return { fill = require("../library").material(id) }
	end)

	-- Suggestions: image filters over pictures, generators elsewhere.
	serve("shader_suggest", function(args)
		local q = string.lower(type(args) == "table" and type(args.query) == "string" and string.sub(args.query, 1, 64) or "")
		local filters = (function()
			local ok, t = pcall(function() return require("../image_effects") end)
			return if ok and type(t) == "table" then t else {}
		end)()
		local out = {}
		for id, row in catalog() do
			if row.picture and not row.warning then
				local key = string.sub(id, 8)
				local isFilter = filters[key] == true
				local fits = if args.image then isFilter else not isFilter
				local hit = q == "" or string.find(string.lower(row.title or id), q, 1, true) ~= nil
				if hit and (q ~= "" or fits) then
					table.insert(out, { id = id, title = row.title or key, filter = isFilter })
				end
			end
		end
		table.sort(out, function(a, b) return a.title < b.title end)
		while #out > 12 do table.remove(out) end
		return { shaders = out }
	end)

	-- ── agent tool ──────────────────────────────────────────────────────
	local function commit(did: string, ops: any, label: string, chat: any, expected: any): any
		return env.exclusive(did, function()
			local d = env.held(did)
			if expected ~= nil and expected ~= d.version then
				return { error = "Design changed. Read state and rebase this edit.", version = d.version, did = did }
			end
			local draft = Edit.draft(d)
			local ok, made = pcall(Ops.run, draft, ops)
			if not ok then
				Designs.rollback(d)
				return { error = if type(made) == "table" and made.draft_error then made.draft_error else tostring(made) }
			end
			draft:finish()
			local c = Designs.commit(d, label, "agent", chat)
			env.tell_changed(d, c, "agent", label, chat, nil, made)
			return { did = did, version = d.version }
		end)
	end

	local function values_of(args: any): (any, string?)
		local u = args.uniforms
		if u == nil or u == "" then return nil end
		if type(u) == "string" then
			if #u > 6000 then return nil, "Use at most 6000 characters of uniforms" end
			local ok, t = pcall(z.json.decode, u)
			if not ok or type(t) ~= "table" then return nil, "uniforms must be a JSON object" end
			u = t
		end
		return u
	end

	z.tool({
		name = "design_shader",
		run = function(args: any, call: any): any
			local chat = call and call.chat
			local action = args.action or (if args.source and args.target then "apply" elseif args.source then "check" else "list")
			if action == "check" then
				local parsed = Shader.parse(args.source)
				return { errors = parsed.errors, uniforms = described(parsed),
					note = "Declarations follow the format's rules. The local renderer compiles and reports GLSL errors with line numbers on first use." }
			end
			if type(args.did) ~= "string" then return { error = "Pass did" } end
			local ok, d = pcall(env.held, args.did)
			if not ok then return { error = "Design not found" } end
			if action == "list" then
				return { did = d.did, version = d.version, shaders = used_in(d.doc) }
			end
			if type(args.target) ~= "string" then return { error = "Pass target, a layer id" } end
			local okn, node = pcall(node_of, d, args.target)
			if not okn then return { error = "Layer not found" } end
			if action == "read" then
				return { did = d.did, version = d.version, layers = layers_of(node) }
			end
			local values, why = values_of(args)
			if why then return { error = why } end
			if action == "apply" then
				local key, path = args.key, args.path
				if type(args.source) == "string" then
					local parsed
					key, parsed = Shader.put(args.source, args.name or args.path)
					if not key then return { error = "The shader has errors", errors = parsed.errors } end
				elseif type(args.library) == "string" then
					local text = library_source((string.gsub(args.library, "^preset/(.+)%-%d+$", "shader/%1")))
					if not text then return { error = "Unknown library shader" } end
					key = Shader.put(text, string.match(args.library, "[^/]+$"))
					if not key then return { error = "This library shader can't be used as a project shader" } end
				end
				if type(key) ~= "string" or not Shader.get(key) then return { error = "Pass source, key or library" } end
				path = if type(path) == "string" and string.match(path, "^shaders/[%w%-_%.]+%.glsl$") then path else Shader.path_of(args.name or key)
				local as = if args.as == "effect" then "effect" else "fill"
				local props = {}
				if as == "fill" then
					local fills = table.clone(list(node.fill))
					table.insert(fills, Shader.fill(key, { path = path, uniforms = values }))
					props.fill = fills
				else
					if node.type == "text" then return { error = "Put a shader effect on the text's frame" } end
					local fx = table.clone(list(node.effect))
					table.insert(fx, Shader.effect(key, { path = path, uniforms = values }))
					props.effect = fx
				end
				local r = commit(d.did, { { op = "update", id = args.target, props = props } },
					if as == "fill" then "Add shader fill" else "Add shader effect", chat, args.expectedVersion)
				r.key, r.path = key, path
				return r
			elseif action == "uniforms" then
				local where = if args.as == "effect" then "effect" else "fill"
				local items = table.clone(list(if where == "fill" then node.fill else node.effect))
				local index = tonumber(args.index)
				local found
				for i, p in items do
					local hit = if where == "fill" then (Shader.key_of_fill(p) or library_id(p)) ~= nil else (type(p) == "table" and p.type == "shader")
					if hit and (index == nil or index == i) then found = i end
				end
				if not found then return { error = "No shader " .. where .. " on that layer" } end
				local p = z.json.decode(z.json.encode(items[found]))
				if where == "fill" then
					p[SavedNames.KEY] = if type(p[SavedNames.KEY]) == "table" then p[SavedNames.KEY] else { as = p.url }
					p[SavedNames.KEY].shader = if type(p[SavedNames.KEY].shader) == "table" then p[SavedNames.KEY].shader else { type = "shader" }
				end
				local target = if where == "fill" then p[SavedNames.KEY].shader else p
				target.uniforms = target.uniforms or {}
				for k, v in values or {} do
					if type(k) == "string" and #k <= 64 then target.uniforms[k] = v end
				end
				if type(args.time) == "number" and where == "fill" then p[SavedNames.KEY].labTime = math.clamp(args.time, 0, 86400) end
				items[found] = p
				return commit(d.did, { { op = "update", id = args.target, props = { [where] = items } } }, "Shader values", chat, args.expectedVersion)
			end
			return { error = "Unknown action. Use check, list, read, apply or uniforms" }
		end,
	})
end

return M
