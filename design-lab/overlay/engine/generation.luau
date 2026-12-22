--!nonstrict
-- Generation runs: art for a layer from a configured local model, editable SVG
-- from a configured SVG generator, an attributed photo from an approved stock
-- source, or a request a chat agent fulfils with its own authorized tools.
-- Nothing is inferred from a login and nothing calls a remote service by
-- itself: local providers are the ones the person configured for the worker
-- (shaders/generators.cjs), and the agent route only drafts or reports work.
--
-- Every request is a job (engine/gen_jobs.luau) on its layer, kept with its
-- brief, provider, references and the fill it would replace. Jobs can be
-- cancelled, retried, iterated with a new brief, discarded, used anyway after
-- a conflict, or rolled back to the previous fill. Linked variants of one run
-- become a Variations set on the layer (engine/variations.luau), so they flip
-- in the canvas like any other versions.
local Designs = require("./designs")
local Edit = require("./edit")
local Images = require("./images")
local Resolve = require("./resolve")
local U = require("./util")
local svgTarget = require("./svg_target")

local MAX_PROMPT = 1000 -- the worker's limit, art direction included
local MAX_DIRECTION = 600
local MAX_VARIANTS = 4
local KEEP_SVG = 256 * 1024 -- an SVG result kept for "Use anyway"
local TERMINAL = { completed = true, failed = true, conflict = true, cancelled = true }

local AGENT = {
	image = { id = "agent", label = "Chat agent", kind = "image", route = "agent" },
	svg = { id = "agent", label = "Agent-authored SVG", kind = "svg", route = "agent" },
}

local function editable(draft, id)
	local f = draft:find(id)
	if not f then return nil, "The target layer no longer exists" end
	local node = f.node
	while f do
		if f.node.locked then return nil, "The target or its parent is locked" end
		f = if f.parent then draft:find(f.parent.id) else nil
	end
	return node
end

-- Resolve auto layout once per containing screen when explicit sizes are absent.
local function dimensions(draft, id, node, boxes)
	local w, h = node.width, node.height
	if type(w) ~= "number" or type(h) ~= "number" then
		if not boxes[id] then
			local ok, roots = pcall(draft.laid_out, draft, id)
			if ok then
				Resolve.walk(roots, function(n)
					if n.__box then boxes[n.id] = n.__box end
					return true
				end)
			end
		end
		local box = boxes[id] or {}
		w, h = box.w, box.h
	end
	if type(w) ~= "number" or type(h) ~= "number" or w <= 0 or h <= 0 then
		return 1024, 1024
	end
	local scale = math.min(2048 / math.max(w, h), math.max(1, 256 / math.min(w, h)))
	return math.clamp(math.round(w * scale), 256, 2048), math.clamp(math.round(h * scale), 256, 2048)
end

local function attach(d, bytes)
	local img = Images.put(bytes)
	local url = "media:" .. img.key
	Images.link(d.did, url, img.key)
	return {did=d.did, width=img.w, height=img.h, key=img.key, fill={type="image", url=url, mode="cover"}}
end

local function children_of(node)
	local ids = {}
	for _, c in (if type(node.children) == "table" then node.children else {}) do
		if type(c) == "table" and c.id then table.insert(ids, c.id) end
	end
	return ids
end

-- The visible image fill's media key, if any.
local function media_key(fill)
	local list = if type(fill) == "table" and fill.type == nil and fill[1] ~= nil then fill else {fill}
	for i = #list, 1, -1 do
		local f = list[i]
		if type(f) == "table" and f.type == "image" and type(f.url) == "string" then
			return string.match(f.url, "^media:(.+)$")
		end
	end
	return nil
end

-- What a job looks like to agents and the window: never the stored SVG text.
local function public(job)
	local out = {}
	for k, v in job do
		if k ~= "svg" and k ~= "did" then out[k] = v end
	end
	out.hasPendingSvg = if job.svg then true else nil
	return out
end

return function(z, controller, exclusive, tell_changed, emit, deps)
	deps = deps or {}
	local DesignsM = deps.Designs or Designs
	local Jobs = deps.Jobs or require("./gen_jobs")({get = DesignsM.kv_get, set = DesignsM.kv_set}, deps.clock)
	local Variations = deps.Variations
	if Variations == nil then
		local ok, m = pcall(function() return require("./variations") end)
		Variations = if ok then m else false
	end
	local M = {jobs = Jobs}
	local recent = {}
	local function notify(did, layer)
		if type(emit) == "function" then pcall(emit, "generation", {did = did, layer = layer}) end
	end

	-- ── providers and routes ───────────────────────────────────────────
	function M.providers(kind)
		local out = {}
		for _, p in controller.providers() do
			if p.kind == kind then
				local row = table.clone(p)
				row.route = "local"
				table.insert(out, row)
			end
		end
		if AGENT[kind] then table.insert(out, table.clone(AGENT[kind])) end
		return out
	end

	-- The provider a request runs on: the one asked for, else the person's
	-- choice while it is still configured, else the first local one, else
	-- the agent route (never for stock).
	function M.route(kind, model)
		local list = M.providers(kind)
		local function named(id)
			for _, p in list do
				if p.id == id then return p end
			end
			return nil
		end
		if model ~= nil then
			local p = named(model)
			if p then return p end
			local ids = {}
			for _, q in list do table.insert(ids, q.id) end
			return nil, if #ids > 0 then `Unknown {kind} provider "{tostring(model)}". Choose one of {table.concat(ids, ", ")}`
				else (if kind == "stock" then "No stock source is set up" else `No {kind} provider is set up`)
		end
		local chosen = named(Jobs.prefs()[kind])
		if chosen then return chosen end
		for _, p in list do
			if p.route == "local" then return p end
		end
		if list[1] then return list[1] end
		return nil, if kind == "stock" then "No stock source is set up" else `No {kind} provider is set up`
	end

	function M.selected()
		local out = {}
		for _, kind in {"image", "svg", "stock"} do
			local p = M.route(kind)
			out[kind] = if p then p.id else nil
		end
		return out
	end

	-- A job's live status from the controller, for jobs whose result never
	-- reached onDone (worker errors, timeouts, cancellations).
	local function refresh(job)
		if job.route ~= "local" or not job.ticket or TERMINAL[job.status] or job.status == "needs_agent" then return job end
		local s = controller.status(job.ticket)
		if s.error and not s.status then
			return Jobs.update(job.did, job.id, {status = "failed", error = "The request expired. Retry to run it again.", ticket = Jobs.NONE}) or job
		end
		if s.status == "generating" and job.status == "queued" then
			return Jobs.update(job.did, job.id, {status = "generating"}) or job
		end
		if TERMINAL[s.status] and not TERMINAL[job.status] then
			return Jobs.update(job.did, job.id, {status = s.status, error = s.error}) or job
		end
		return job
	end

	function M.list(did, layer)
		local out = {}
		local source = if layer then Jobs.for_layer(did, layer) else Jobs.list(did)
		for _, job in table.clone(source) do
			table.insert(out, public(refresh(job)))
		end
		return out
	end

	function M.state(chat)
		local info = controller.state()
		info.svg, info.media = true, true
		info.svgMethod = if info.localSvg then "Generate(frame, prompt, \"svg\") queues the configured SVG generator and places the result"
			else "Write SVG markup and insert editable layers with design_svg"
		info.imageMethod = if info.localImage then "Generate queues local images and applies them automatically"
			else "Use an authorized image tool available in this chat or a supplied asset, then design_media"
		info.providers = {image = M.providers("image"), svg = M.providers("svg"), stock = M.providers("stock")}
		info.selected = M.selected()
		info.recent = {}
		for i = #recent, 1, -1 do
			local item = recent[i]
			if item.chat == chat then
				local job = Jobs.get(item.did, item.job)
				if job then
					job = refresh(job)
					table.insert(info.recent, {did=item.did, layer=job.layer, ticket=job.ticket, job=job.id,
						kind=job.kind, provider=job.provider, status=job.status, error=job.error})
					if #info.recent >= 16 then break end
				end
			end
		end
		return info
	end

	-- ── applying results (always under the Design's lock) ───────────────
	local function commit(d, label, by, chat)
		local c = DesignsM.commit(d, label, by or "agent", chat)
		tell_changed(d, c, by or "agent", label, chat)
		return c
	end

	local function apply_fill(d, draft, layer, fill, label, by, chat)
		local ok, err = pcall(function()
			draft:update(layer, {fill = fill})
			draft:finish()
			commit(d, label, by, chat)
		end)
		if not ok then
			DesignsM.rollback(d)
			return false, err
		end
		return true
	end

	-- A later variant of a run becomes a version of the layer when the run's
	-- first result is still shown (or its set exists). Otherwise it stays on
	-- the job for "Use".
	local function add_variant(d, draft, job, fill)
		if not Variations then return false end
		local sets = Variations.sets_of(d.doc)
		local set = sets and sets[job.layer]
		local f = draft:find(job.layer)
		if not f then return false end
		if set then
			if set.run ~= job.run then return false end
		else
			local shown = nil
			for _, other in Jobs.list(d.did) do
				if other.run == job.run and other.applied and other.result then shown = other end
			end
			if not shown or not U.equal(f.node.fill, {type="image", url=shown.result.url, mode="cover"}) then return false end
		end
		local ok = pcall(function()
			local current = if set then set.current else 1
			Variations.make(draft, job.layer, {{name = `Variant {job.variant}`, props = {fill = fill}}},
				{show = current, original = if set then nil else "Variant 1"}, job.chat)
			local made = Variations.sets_of(draft.d.doc)[job.layer]
			made.run = job.run
			draft:finish()
			commit(d, "Add generated variant", job.by, job.chat)
		end)
		if not ok then DesignsM.rollback(d) end
		return ok
	end

	local function finish_image(did, id, bytes, extra)
		return exclusive(did, function()
			local job = Jobs.get(did, id)
			if not job then return {status="cancelled", error="The request was discarded"} end
			if job.status == "cancelled" then return {status="cancelled", error="Cancelled"} end
			-- We can yield waiting on the lock and storing the result. A job that
			-- timed out meanwhile must never edit later.
			if job.ticket and controller.status(job.ticket).status ~= "generating" then
				Jobs.update(did, id, {status="failed", error="Applying the result timed out. Retry to run it again.", ticket=Jobs.NONE})
				notify(did, job.layer)
				return {status="failed", error="Image request expired"}
			end
			if not DesignsM.exists(did) then
				Jobs.update(did, id, {status="conflict", error="The design was deleted"})
				return {status="conflict", did=did, target=job.layer, error="The design was deleted"}
			end
			local d = DesignsM.get(did)
			local draft = Edit.draft(d)
			local target, reason = editable(draft, job.layer)
			local result = attach(d, bytes)
			local fields = {result = {url=result.fill.url, key=result.key, w=result.width, h=result.height}, ticket = Jobs.NONE}
			if job.kind == "stock" and extra and extra.attribution then
				fields.attribution = extra.attribution
				Jobs.set_credit(result.key, extra.attribution)
			end
			local first = true
			for _, other in Jobs.list(did) do
				if other.run == job.run and other.id ~= job.id and other.applied then first = false end
			end
			if target and not first then
				if add_variant(d, draft, job, result.fill) then
					fields.status, fields.variantAdded = "completed", true
					Jobs.update(did, id, fields)
					notify(did, job.layer)
					return {status="completed", did=did, target=job.layer, version=d.version, variant=job.variant}
				end
			end
			-- Never paint over a replacement, a newer request, a lock or a manual fill.
			local why = reason
			if not why and Jobs.latest_run(did, job.layer) ~= job.run then why = "A newer request for this layer replaced it" end
			if not why and not first then why = "Another variant of this run is shown" end
			if not why and not U.equal(target.fill, job.prior and job.prior.fill) then
				why = "The layer changed while it generated. Use the result or retry."
			end
			if why then
				fields.status, fields.error = "conflict", why
				Jobs.update(did, id, fields)
				notify(did, job.layer)
				return {status="conflict", did=did, target=job.layer, version=d.version, error=why}
			end
			local label = if job.kind == "stock" then "Stock photo" else "Generated image"
			local ok = apply_fill(d, draft, job.layer, result.fill, label, job.by, job.chat)
			if not ok then
				fields.status, fields.error = "failed", "Could not apply the image"
				Jobs.update(did, id, fields)
				notify(did, job.layer)
				return {status="failed", error="Could not apply the image"}
			end
			fields.status, fields.applied, fields.error = "completed", true, Jobs.NONE
			Jobs.update(did, id, fields)
			notify(did, job.layer)
			return {status="completed", did=did, target=job.layer, version=d.version, fill=result.fill,
				width=result.width, height=result.height, attribution=fields.attribution}
		end)
	end

	-- svg_target signs its commit as the agent; a job the person started is
	-- theirs (no agent presence or agent effect on the canvas).
	local function place_svg(d, job, text)
		local args = {did=d.did, target=job.layer, expectedVersion=d.version, svg=text, name=string.sub(job.prompt, 1, 40)}
		if job.by ~= "user" then
			return svgTarget(d, args, job.chat, tell_changed, deps.svg_deps)
		end
		local as_user = setmetatable({commit = function(dd, label)
			return DesignsM.commit(dd, label, "user")
		end}, {__index = DesignsM})
		local function tell(dd, c, _, label, _, ids)
			return tell_changed(dd, c, "user", label, nil, ids)
		end
		local sd = {Designs = as_user, AgentFx = false}
		if deps.svg_deps then
			for k, v in deps.svg_deps do
				if k ~= "Designs" and k ~= "AgentFx" then sd[k] = v end
			end
		end
		return svgTarget(d, args, nil, tell, sd)
	end

	local function finish_svg(did, id, text)
		return exclusive(did, function()
			local job = Jobs.get(did, id)
			if not job then return {status="cancelled", error="The request was discarded"} end
			if job.status == "cancelled" then return {status="cancelled", error="Cancelled"} end
			-- We can yield waiting on the lock and storing the result. A job that
			-- timed out meanwhile must never edit later.
			if job.ticket and controller.status(job.ticket).status ~= "generating" then
				Jobs.update(did, id, {status="failed", error="Applying the result timed out. Retry to run it again.", ticket=Jobs.NONE})
				notify(did, job.layer)
				return {status="failed", error="Image request expired"}
			end
			if not DesignsM.exists(did) then
				Jobs.update(did, id, {status="conflict", error="The design was deleted"})
				return {status="conflict", error="The design was deleted"}
			end
			local d = DesignsM.get(did)
			local draft = Edit.draft(d)
			local target, reason = editable(draft, job.layer)
			local why = reason
			if not why and target.type ~= "frame" then why = "The target is no longer a frame" end
			if not why and Jobs.latest_run(did, job.layer) ~= job.run then why = "A newer request for this layer replaced it" end
			if not why and not U.equal(children_of(target), job.prior and job.prior.children or {}) then
				why = "The frame's layers changed while it generated. Use the result or retry."
			end
			if why then
				Jobs.update(did, id, {status="conflict", error=why, ticket=Jobs.NONE, svg=if #text <= KEEP_SVG then text else nil})
				notify(did, job.layer)
				return {status="conflict", target=job.layer, version=d.version, error=why}
			end
			local res = place_svg(d, job, text)
			if res.error then
				Jobs.update(did, id, {status="failed", error=tostring(res.error), ticket=Jobs.NONE})
				notify(did, job.layer)
				return {status="failed", error=tostring(res.error)}
			end
			Jobs.update(did, id, {status="completed", applied=true, result={id=res.id}, ticket=Jobs.NONE, error=Jobs.NONE})
			notify(did, job.layer)
			return {status="completed", target=job.layer, version=res.version, id=res.id}
		end)
	end

	local function compose(job)
		local text = job.prompt
		if job.direction and job.direction ~= "" then text ..= "\n\nArt direction: " .. job.direction end
		return text
	end

	local function references(job, provider)
		if job.kind == "stock" or not job.refs or #job.refs == 0 then return nil, nil end
		if not provider.references then return nil, `{provider.label} ignores reference images` end
		local out = {}
		for _, key in job.refs do
			local img = Images.get(key)
			if img and img.base64 and #img.base64 <= 4 * 1024 * 1024 then table.insert(out, img.base64) end
			if #out >= 4 then break end
		end
		return if #out > 0 then out else nil, nil
	end

	-- Hands a local job to the controller. Never waits.
	local function start(job, provider)
		local refs, note = references(job, provider)
		local did, id = job.did, job.id
		local reply = controller.enqueue({kind=job.kind, provider=provider.id, prompt=compose(job), width=job.width,
			height=job.height, seed=job.seed, references=refs}, function(payload, extra)
			if job.kind == "svg" then return finish_svg(did, id, payload) end
			return finish_image(did, id, payload, extra)
		end)
		if not reply.ticket then
			Jobs.update(did, id, {status="failed", error=reply.error or "Could not schedule generation", note=note})
			return false, reply.error
		end
		Jobs.track(reply.ticket)
		Jobs.update(did, id, {status=reply.status or "queued", ticket=reply.ticket, note=note})
		return true
	end

	-- One run: `variants` linked jobs on one layer sharing brief, direction,
	-- references and consecutive seeds. Returns the jobs (public view).
	local function run(d, draft, r, opts, by, chat, boxes)
		local layer, kind = r.layer, r.kind or "image"
		local node, why = editable(draft, layer)
		if not node then return nil, why end
		if kind ~= "image" and kind ~= "svg" and kind ~= "stock" then return nil, "Expected image, svg or stock" end
		if type(r.prompt) ~= "string" or not string.find(r.prompt, "%S") then
			return nil, if kind == "stock" then "Search for something" else "Describe what to generate"
		end
		if kind == "svg" and node.type ~= "frame" then return nil, "Use a frame as the SVG target" end
		local provider, perr = M.route(kind, opts.model)
		if not provider then return nil, perr end
		local direction = if type(opts.direction) == "string" then opts.direction else Jobs.direction(d.did)
		direction = string.sub(direction, 1, MAX_DIRECTION)
		if kind == "stock" then direction = "" end
		-- References: the Design's enabled set by default, an explicit list of
		-- media keys, or none (false). Stock searches never take any.
		local refs = {}
		if type(opts.references) == "table" then
			for _, key in opts.references do
				if type(key) == "string" and #refs < 4 then table.insert(refs, key) end
			end
		elseif opts.references ~= false then
			for _, ref in Jobs.refs(d.did) do
				if ref.on ~= false and #refs < 4 then table.insert(refs, ref.key) end
			end
		end
		if kind == "stock" then refs = {} end
		local n = 1
		if kind == "image" and provider.route == "local" then
			n = math.clamp(math.floor(tonumber(opts.variants) or 1), 1, MAX_VARIANTS)
		end
		local prompt = string.sub(r.prompt, 1, 4000)
		local composed_len = utf8.len(prompt) or #prompt
		if direction ~= "" then composed_len += 16 + (utf8.len(direction) or #direction) end
		if provider.route == "local" and composed_len > MAX_PROMPT then
			return nil, `The brief and art direction are longer than {MAX_PROMPT} characters`
		end
		local w, h = dimensions(draft, layer, node, boxes)
		local seed = if type(opts.seed) == "number" then math.clamp(math.floor(opts.seed), 0, 4294967295 - MAX_VARIANTS)
			else math.random(0, 2147483647)
		local runId = Jobs.new_id("run")
		local made = {}
		for v = 1, n do
			local job = Jobs.add(d.did, {
				layer = layer, kind = kind, provider = provider.id, providerLabel = provider.label, route = provider.route,
				prompt = prompt, direction = if direction ~= "" then direction else nil, refs = refs,
				run = runId, variant = v, of = n, seed = if kind == "stock" then nil else seed + v - 1,
				width = if kind == "stock" then nil else w, height = if kind == "stock" then nil else h,
				parent = opts.parent, status = "queued", by = by, chat = chat,
				prior = if kind == "svg" then {children = children_of(node)} else {fill = U.deep_copy(node.fill)},
			})
			if provider.route == "local" then
				start(job, provider)
			else
				Jobs.update(d.did, job.id, {status = "needs_agent",
					tool = if kind == "svg" then "design_svg" else "design_media"})
			end
			table.insert(recent, {did = d.did, job = job.id, chat = chat})
			if #recent > 64 then table.remove(recent, 1) end
			table.insert(made, Jobs.get(d.did, job.id))
		end
		notify(d.did, layer)
		return made
	end
	M.run = run

	-- design_execute's Generate calls, after the snippet committed.
	function M.submit(d, draft, chat)
		local boxes = {}
		for _, request in draft.generation do
			local ok, made, why = pcall(run, d, draft, request, request.opts or {}, "agent", chat, boxes)
			request.did, request.expectedVersion = d.did, d.version
			if not ok then
				print("Design Lab generation: " .. tostring(made))
				request.status, request.error = "failed", "Could not schedule generation"
			elseif not made then
				request.status, request.error = "failed", why
			else
				local first = made[1]
				request.status, request.job, request.run = first.status, first.id, first.run
				request.provider, request.ticket, request.error = first.provider, first.ticket, first.error
				request.width, request.height = first.width, first.height
				if #made > 1 then
					request.variants = {}
					for _, job in made do
						table.insert(request.variants, {job=job.id, ticket=job.ticket, status=job.status})
					end
				end
				if first.status == "needs_agent" then
					request.tool = first.tool
				elseif first.ticket then
					request.tool = "design_generate"
				end
				if first.note then request.note = first.note end
			end
			request.opts = nil
		end
		return draft.generation
	end

	-- ── actions from the window and design_generation ──────────────────
	local function job_of(args)
		if type(args.did) ~= "string" or type(args.job) ~= "string" then error("Supply did and job", 0) end
		local job = Jobs.get(args.did, args.job)
		if not job then error("Unknown job. It may have been discarded.", 0) end
		return job
	end

	local actions = {}

	function actions.list(args)
		assert(type(args.did) == "string", "Supply a design id")
		local out = {jobs = M.list(args.did, args.layer), references = Jobs.refs(args.did),
			direction = Jobs.direction(args.did), providers = {image = M.providers("image"), svg = M.providers("svg"),
			stock = M.providers("stock")}, selected = M.selected()}
		if type(args.layer) == "string" and DesignsM.exists(args.did) then
			local d = DesignsM.get(args.did)
			local f = Edit.draft(d):find(args.layer)
			if f then
				out.layer = {id = args.layer, name = f.node.name, type = f.node.type}
				local key = media_key(f.node.fill)
				if key then
					out.layer.image = key
					out.credit = Jobs.credit(key)
				end
			end
		end
		return out
	end

	function actions.submit(args, chat, by)
		assert(type(args.did) == "string" and type(args.layer) == "string", "Supply did and layer")
		return exclusive(args.did, function()
			if not DesignsM.exists(args.did) then error("Design not found", 0) end
			local d = DesignsM.get(args.did)
			local draft = Edit.draft(d)
			local made, why = run(d, draft, {layer = args.layer, prompt = args.prompt, kind = args.kind},
				{model = args.model, variants = args.variants, seed = args.seed, references = args.references,
					direction = args.direction, parent = args.parent}, by or "user", chat, {})
			if not made then return {error = why} end
			local out = {}
			for _, job in made do table.insert(out, public(job)) end
			return {jobs = out, version = d.version}
		end)
	end

	function actions.cancel(args)
		local job = job_of(args)
		if TERMINAL[job.status] then return {job = public(job)} end
		if job.ticket then
			local s = controller.cancel(job.ticket)
			if s.status == "applying" then return {error = "The result is being applied"} end
		end
		job = Jobs.update(args.did, job.id, {status = "cancelled", error = Jobs.NONE, ticket = Jobs.NONE})
		notify(args.did, job.layer)
		return {job = public(job)}
	end

	-- Retry (same brief) or iterate (a new brief), linked to the job it came from.
	function actions.retry(args, chat, by)
		local job = job_of(args)
		if Jobs.ACTIVE[job.status] then return {error = "This request is still running. Cancel it first."} end
		local res = actions.submit({did = args.did, layer = job.layer, kind = job.kind,
			prompt = if type(args.prompt) == "string" and string.find(args.prompt, "%S") then args.prompt else job.prompt,
			model = args.model or (if job.provider ~= nil then job.provider else nil),
			variants = args.variants or job.of, references = if job.refs and #job.refs > 0 then job.refs else false,
			direction = job.direction or "", parent = job.id}, chat, by)
		if not res.error and (job.status == "failed" or job.status == "cancelled") and args.keep ~= true then
			Jobs.remove(args.did, job.id)
		end
		return res
	end
	actions.iterate = actions.retry

	function actions.discard(args)
		local job = job_of(args)
		if Jobs.ACTIVE[job.status] then return {error = "Cancel the request before discarding it"} end
		Jobs.remove(args.did, job.id)
		notify(args.did, job.layer)
		return {discarded = job.id}
	end

	-- Clear every finished job of a layer (or the design).
	function actions.clear(args)
		assert(type(args.did) == "string", "Supply a design id")
		local n = 0
		for _, job in table.clone(Jobs.list(args.did)) do
			if not Jobs.ACTIVE[job.status] and (args.layer == nil or job.layer == args.layer) then
				Jobs.remove(args.did, job.id)
				n += 1
			end
		end
		notify(args.did, args.layer)
		return {cleared = n}
	end

	-- The fill the job replaced comes back (one undo step).
	function actions.restore(args, chat, by)
		local job = job_of(args)
		return exclusive(args.did, function()
			local d = DesignsM.get(args.did)
			local draft = Edit.draft(d)
			local target, why = editable(draft, job.layer)
			if not target then return {error = why} end
			if job.kind == "svg" then
				if not (job.result and job.result.id and draft:find(job.result.id)) then
					return {error = "The generated SVG is no longer in this frame"}
				end
				local ok, err = pcall(function()
					draft:delete({job.result.id})
					draft:finish()
					commit(d, "Remove generated SVG", by or "user", chat)
				end)
				if not ok then
					DesignsM.rollback(d)
					return {error = tostring(err)}
				end
			else
				if not job.prior then return {error = "Nothing to restore"} end
				local fill = job.prior.fill
				local ok = apply_fill(d, draft, job.layer, if fill == nil then "__null" else U.deep_copy(fill), "Restore previous fill", by or "user", chat)
				if not ok then return {error = "Could not restore the fill"} end
			end
			job = Jobs.update(args.did, job.id, {restored = true, applied = false})
			notify(args.did, job.layer)
			return {job = public(job), version = d.version}
		end)
	end

	-- A kept result (a conflict, a variant left on the job) goes on the layer.
	function actions.use(args, chat, by)
		local job = job_of(args)
		return exclusive(args.did, function()
			local d = DesignsM.get(args.did)
			local draft = Edit.draft(d)
			local target, why = editable(draft, job.layer)
			if not target then return {error = why} end
			if job.kind == "svg" then
				if not job.svg then return {error = "Retry to generate this SVG again"} end
				if target.type ~= "frame" then return {error = "The target is no longer a frame"} end
				local res = place_svg(d, job, job.svg)
				if res.error then return {error = tostring(res.error)} end
				job = Jobs.update(args.did, job.id, {status = "completed", applied = true, restored = false,
					result = {id = res.id}, svg = Jobs.NONE, error = Jobs.NONE})
			else
				if not (job.result and job.result.url) then return {error = "This request has no image yet"} end
				local prior = U.deep_copy(target.fill)
				local ok = apply_fill(d, draft, job.layer, {type = "image", url = job.result.url, mode = "cover"},
					if job.kind == "stock" then "Use stock photo" else "Use generated image", by or "user", chat)
				if not ok then return {error = "Could not apply the image"} end
				job = Jobs.update(args.did, job.id, {status = "completed", applied = true, restored = false,
					prior = {fill = prior}, error = Jobs.NONE})
			end
			notify(args.did, job.layer)
			return {job = public(job), version = d.version}
		end)
	end
	actions.use_variant = actions.use

	function actions.prefs(args)
		local kind = args.kind
		assert(kind == "image" or kind == "svg" or kind == "stock", "Expected image, svg or stock")
		if args.model == nil or args.model == "" then
			Jobs.set_pref(kind, nil)
		else
			local p, why = M.route(kind, args.model)
			if not p then return {error = why} end
			Jobs.set_pref(kind, p.id)
		end
		notify(nil, nil)
		return {selected = M.selected()}
	end

	function actions.references(args)
		assert(type(args.did) == "string", "Supply a design id")
		local did = args.did
		if type(args.add) == "string" then
			-- a layer id: its visible image fill becomes a reference
			local d = DesignsM.get(did)
			local f = Edit.draft(d):find(args.add)
			if not f then return {error = "That layer no longer exists"} end
			local key = media_key(f.node.fill)
			if not key then return {error = "Select a layer with an image fill"} end
			local ok, why = Jobs.add_ref(did, {key = key, name = f.node.name})
			if not ok then return {error = why} end
		elseif type(args.key) == "string" and args.remove == true then
			local list = {}
			for _, r in Jobs.refs(did) do
				if r.key ~= args.key then table.insert(list, r) end
			end
			Jobs.set_refs(did, list)
		elseif type(args.key) == "string" and type(args.on) == "boolean" then
			local list = Jobs.refs(did)
			for _, r in list do
				if r.key == args.key then r.on = args.on end
			end
			Jobs.set_refs(did, list)
		end
		notify(did, nil)
		return {references = Jobs.refs(did)}
	end

	function actions.direction(args)
		assert(type(args.did) == "string", "Supply a design id")
		if type(args.text) ~= "string" then return {direction = Jobs.direction(args.did)} end
		local text = string.sub((string.gsub(args.text, "^%s+", "")), 1, MAX_DIRECTION)
		text = (string.gsub(text, "%s+$", ""))
		Jobs.set_direction(args.did, text)
		notify(args.did, nil)
		return {direction = text}
	end

	function M.action(args, chat, by)
		if type(args) ~= "table" then args = {} end
		local name = args.action or "list"
		local fn = actions[name]
		if not fn then return {error = "Expected list, submit, cancel, retry, iterate, discard, clear, restore, use, prefs, references or direction"} end
		local ok, res = pcall(fn, args, chat, by)
		if not ok then
			local msg = string.gsub(tostring(res), "^[^%s:]+:%d+: ", "")
			return {error = msg}
		end
		return res
	end

	-- An agent fulfilled a needs_agent job on this layer itself.
	local function fulfilled(did, layer, kind, result)
		for _, job in Jobs.for_layer(did, layer) do
			if job.status == "needs_agent" and (job.kind == kind or (kind == "image" and job.kind == "stock")) then
				Jobs.update(did, job.id, {status = "completed", applied = true, result = result, tool = Jobs.NONE})
				notify(did, layer)
				return
			end
		end
	end

	local function targeted(args, call, vector)
		if type(args.did) ~= "string" or type(args.target) ~= "string" or type(args.expectedVersion) ~= "number" then
			return {error="Supply did, target and expectedVersion from the current design"}
		end
		return exclusive(args.did, function()
			if not DesignsM.exists(args.did) then return {error="Design not found"} end
			local d = DesignsM.get(args.did)
			if d.version ~= args.expectedVersion then
				return {error="Design changed. Re-read the target before applying.", version=d.version, did=d.did}
			end
			local chat = call and call.chat
			if vector then
				local res = svgTarget(d, args, chat, tell_changed)
				if type(res) == "table" and not res.error then fulfilled(d.did, args.target, "svg", {id = res.id}) end
				return res
			end
			local draft = Edit.draft(d)
			local node, why = editable(draft, args.target)
			if not node then return {error=why, version=d.version} end
			local result = attach(d, args.base64)
			local ok = apply_fill(d, draft, args.target, result.fill, "Apply image", "agent", chat)
			if not ok then return {error="Could not apply the image", status="failed"} end
			fulfilled(d.did, args.target, "image", {url = result.fill.url, key = result.key, w = result.width, h = result.height})
			result.target, result.version, result.status = args.target, d.version, "completed"
			return result
		end)
	end

	M.targeted = targeted
	if z and type(z.tool) == "function" then
		z.tool({name="design_media", run=function(args, call)
			if args.target ~= nil or args.expectedVersion ~= nil then return targeted(args, call, false) end
			if type(args.did) ~= "string" then return {error="Supply a design id"} end
			return exclusive(args.did, function()
				return attach(DesignsM.get(args.did), args.base64)
			end)
		end})
		z.tool({name="design_generation", run=function(args, call)
			return M.action(args, call and call.chat, "agent")
		end})
	end
	return M
end
