--!nonstrict
-- Live browser, service side (Pen parity 122-127, 137, 155).
--
-- browser_layers {did}       every browser layer of a Design: {id, name, url, deviceId, zoom}
-- browser_lab {did, id, set?, keep?, drop?}  lab settings and kept preview (M.lab)
-- browser_open {did?, url, device?, name?}  (and the agent tool design_browser_open)
--     an agent's preview: checked, then offered to the window as an event
--     "browser_preview". Nothing loads until the person opens it there.
local Model = require("../browser_model")

local M = { id = "19-browser" }

local function walk(list: any, out: { any }, depth: number)
	if type(list) ~= "table" or depth > 64 then
		return
	end
	for _, n in list do
		if type(n) == "table" then
			local pn = Model.browser_of(n)
			if pn and type(n.id) == "string" then
				table.insert(out, {
					id = n.id,
					name = n.name,
					url = if type(pn.url) == "string" then pn.url else "",
					deviceId = if type(pn.deviceId) == "string" then pn.deviceId else nil,
					zoom = if type(pn.zoom) == "number" then pn.zoom else nil,
					scrollX = pn.scrollX,
					scrollY = pn.scrollY,
					lab = Model.lab_of(n),
				})
			end
			walk(n.children, out, depth + 1)
		end
	end
end

function M.layers(doc: any): { any }
	local out = {}
	walk(if type(doc) == "table" then doc.children else nil, out, 0)
	return out
end

-- The checked offer for an agent's preview request, or an error.
function M.offer(args: any, chat: string?): any
	if type(args) ~= "table" or type(args.url) ~= "string" then
		return { error = "design_browser_open needs url (http, https or localhost)" }
	end
	local r = Model.resolve(args.url, {})
	if not r.ok or (r.kind ~= "web" and r.kind ~= "local") then
		return { error = r.why or "Only http, https and localhost previews open from an agent" }
	end
	local dev = if type(args.device) == "string" and Model.device(args.device).id == args.device then args.device else nil
	return {
		did = if type(args.did) == "string" then args.did else nil,
		url = r.url,
		device = dev,
		name = if type(args.name) == "string" then string.sub(args.name, 1, 80) else nil,
		chat = chat,
		at = os.time(),
	}
end

local function deps_of(d: any?): any
	d = if type(d) == "table" then d else {}
	local function lazy(name: string, path: string): any
		if d[name] ~= nil then
			return d[name]
		end
		return require(path)
	end
	return {
		Edit = lazy("Edit", "../edit"),
		Designs = lazy("Designs", "../designs"),
		Images = lazy("Images", "../images"),
		NULL = if d.NULL ~= nil then d.NULL else lazy("U", "../util").NULL,
	}
end

-- Lab settings of one browser layer, and its kept preview, as one undoable
-- commit. args = { id, set = { keepPreview?, playLive? }, keep = { base64,
-- w, h, url, at }?, drop = true? }. A preview is kept only on a layer whose
-- person turned Keep preview on; turning it off drops what was kept.
function M.lab(d: any, args: any, tell_changed: any?, deps: any?): any
	local D = deps_of(deps)
	if type(args) ~= "table" or type(args.id) ~= "string" then
		return { error = "browser_lab needs id" }
	end
	local okdr, draft = pcall(D.Edit.draft, d)
	if not okdr then
		return { error = "Couldn't read the Design" }
	end
	local f = draft:find(args.id)
	local node = f and f.node
	if not Model.browser_of(node) then
		return { error = "That isn't a browser layer" }
	end
	local lab = Model.lab_of(node)
	local set = if type(args.set) == "table" then args.set else {}
	local fields = {}
	for _, k in { "keepPreview", "playLive" } do
		if set[k] ~= nil then
			fields[k] = set[k] == true
		end
	end
	local keep_on = if fields.keepPreview ~= nil then fields.keepPreview else lab.keepPreview == true
	local media, meta = nil, nil
	local label = "Browser settings"
	if type(args.keep) == "table" then
		if not keep_on then
			return { error = "Keep preview is off for this layer: turn it on to save previews into the Design" }
		end
		local b64 = args.keep.base64
		if type(b64) ~= "string" or #b64 == 0 or #b64 > Model.PREVIEW_MAX_B64 or string.find(b64, "[^%w%+/=]") then
			return { error = "That preview can't be kept" }
		end
		local okp, img = pcall(D.Images.put, b64)
		if not okp or type(img) ~= "table" or not img.key or img.mime ~= "image/png" then
			return { error = "The preview couldn't be stored" }
		end
		media = "media:" .. img.key
		meta = { w = tonumber(args.keep.w), h = tonumber(args.keep.h), url = args.keep.url, at = tonumber(args.keep.at) }
		pcall(D.Images.link, d.did, media, img.key)
		label = "Browser preview"
	end
	local ops = {}
	local function add(id: string, props: any)
		for _, op in ops do
			if op.id == id then
				for k, v in props do
					op.props[k] = v
				end
				return
			end
		end
		table.insert(ops, { id = id, props = props })
	end
	if media or ((args.drop or not keep_on) and lab.preview) then
		local list, why = Model.preview_ops(node, media, meta, D.NULL)
		if not list then
			return { error = why }
		end
		for _, op in list do
			add(op.id, op.props)
		end
		if not media then
			label = "Remove browser preview"
		end
	end
	if next(fields) then
		-- (after the preview ops: the stash they wrote is the base here)
		local probe = table.clone(node)
		for _, op in ops do
			if op.id == node.id and op.props[Model.STASH] then
				probe[Model.STASH] = op.props[Model.STASH]
			end
		end
		local props = Model.lab_change(probe, fields)
		if props then
			add(node.id, props)
		end
	end
	if #ops == 0 then
		return { did = d.did, version = d.version, unchanged = true }
	end
	local ok, err = pcall(function()
		for _, op in ops do
			draft:update(op.id, op.props)
		end
		draft:finish()
	end)
	if not ok then
		pcall(D.Designs.rollback, d)
		return { error = "The browser layer couldn't be changed: " .. tostring(err) }
	end
	local okc, c = pcall(D.Designs.commit, d, label, "you")
	if not okc then
		pcall(D.Designs.rollback, d)
		return { error = "The change couldn't be saved" }
	end
	if c and type(tell_changed) == "function" then
		pcall(tell_changed, d, c, "you", label, nil, { args.id })
	end
	return { did = d.did, version = d.version, id = args.id, preview = media, lab = Model.lab_of(node) }
end

function M.install(env: any)
	local held, serve, emit = env.held, env.serve, env.emit
	serve("browser_lab", function(args: any)
		local function run(): any
			return M.lab(held(args.did), args, env.tell_changed, nil)
		end
		if type(env.exclusive) == "function" then
			return env.exclusive(args.did, run)
		end
		return run()
	end, true)
	serve("browser_layers", function(args: any)
		local d = held(args.did)
		return { did = d.did, version = d.version, layers = M.layers(d.doc) }
	end)
	local function open(args: any, call: any): any
		local offer = M.offer(args, call and call.chat)
		if offer.error then
			return offer
		end
		if offer.did then
			local ok = pcall(held, offer.did)
			if not ok then
				return { error = "Design not found" }
			end
		end
		emit("browser_preview", offer)
		return { status = "offered", url = offer.url, device = offer.device,
			note = "The person sees an Open preview prompt in Design Lab; the page loads only after they accept." }
	end
	serve("browser_open", function(args: any)
		return open(args, nil)
	end, true)
	if env.zeron and env.zeron.tool then
		env.zeron.tool({ name = "design_browser_open", run = function(args: any, call: any): any
			return open(args, call)
		end })
	end
end

return M
