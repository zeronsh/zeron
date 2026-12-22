--!nonstrict
-- The per-layer generation queue (overlay/engine/generation.luau with
-- gen_jobs.luau) over a fake Design store, draft, image table, SVG placer,
-- Variations and controller: routing to the chosen model, the agent route,
-- conflicts that keep the result, cancel, retry, iterate, restore, use,
-- linked variants, references, art direction, stock credits, restarts.
-- Run from the checkout root:
--   luau design-lab/tests/generation_jobs_test.luau -a "$(cat design-lab/overlay/engine/generation.luau)" "$(cat design-lab/overlay/engine/gen_jobs.luau)"
local GEN_SRC, JOBS_SRC = ...
assert(GEN_SRC and JOBS_SRC, "pass generation.luau and gen_jobs.luau as arguments")

local failures, passed = 0, 0
local function test(name, f)
	local okr, err = pcall(f)
	if okr then passed += 1 else failures += 1 print("FAIL " .. name .. ": " .. tostring(err)) end
end
local function eq(a, b, what)
	if a ~= b then error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2) end
end
local function ok(v, what) if not v then error(what or "expected true", 2) end end

local function deep_copy(v)
	if type(v) ~= "table" then return v end
	local o = {}
	for k, x in v do o[k] = deep_copy(x) end
	return o
end
local function equal(a, b)
	if type(a) ~= type(b) then return false end
	if type(a) ~= "table" then return a == b end
	for k, v in a do if not equal(v, b[k]) then return false end end
	for k in b do if a[k] == nil then return false end end
	return true
end
local U = { deep_copy = deep_copy, equal = equal }

local function load(src, name, env)
	local f = assert(loadstring(src, name))
	setfenv(f, setmetatable(env, { __index = getfenv() }))
	return f()
end

-- ── a world ───────────────────────────────────────────────────────────────
local function world()
	local W = { t = 100, kv = {}, commits = {}, changed = {}, events = {}, enq = {}, svgs = {} }
	local docs = {}
	local Designs = {}
	function Designs.exists(did) return docs[did] ~= nil end
	function Designs.get(did) return assert(docs[did], "no design") end
	function Designs.commit(d, label, by, chat)
		d.version += 1
		d.saved = deep_copy(d.doc)
		table.insert(W.commits, { label = label, by = by })
		return { version = d.version }
	end
	function Designs.rollback(d) d.doc = deep_copy(d.saved) end
	function Designs.kv_get(k) return deep_copy(W.kv[k]) end
	function Designs.kv_set(k, v) W.kv[k] = deep_copy(v) end
	W.Designs = Designs
	function W.design(did, children)
		docs[did] = { did = did, version = 1, doc = { children = children } }
		docs[did].saved = deep_copy(docs[did].doc)
		return docs[did]
	end

	local function find_in(list, id, parent)
		for i, n in list do
			if n.id == id then return { node = n, list = list, index = i, parent = parent } end
			if type(n.children) == "table" then
				local f = find_in(n.children, id, n)
				if f then return f end
			end
		end
		return nil
	end
	local Edit = {}
	function Edit.draft(d)
		local D = { d = d }
		function D:find(id) return find_in(d.doc.children, id, nil) end
		function D:update(id, props)
			local f = assert(self:find(id))
			for k, v in props do f.node[k] = if v == "__null" then nil else v end
		end
		function D:delete(ids)
			for _, id in ids do
				local f = assert(self:find(id))
				table.remove(f.list, f.index)
			end
		end
		function D:finish() end
		function D:laid_out() return {} end
		function D:copy() error("unused") end
		return D
	end
	W.Edit = Edit
	local Images = {}
	function Images.put(b) return { key = "k" .. b, w = 64, h = 32 } end
	function Images.link() end
	function Images.get(key) return { key = key, base64 = "B64" .. key } end
	-- (signs as the agent, as the real svg_target does, unless deps.Designs differs)
	local function svgTarget(d, args, chat, tell, deps)
		table.insert(W.svgs, args)
		if args.svg == "bad" then return { error = "Invalid SVG" } end
		local f = find_in(d.doc.children, args.target, nil)
		f.node.children = f.node.children or {}
		local id = "svg-" .. #W.svgs
		table.insert(f.node.children, { id = id, type = "frame" })
		local D = if deps and deps.Designs then deps.Designs else Designs
		local c = D.commit(d, "SVG " .. tostring(args.name), "agent", chat)
		W.svg_fx = deps and deps.AgentFx
		if tell then tell(d, c, "agent", "SVG", chat, { id }) end
		return { id = id, version = d.version }
	end
	-- Variations: the slot holds a list of fills, enough to see the set grow.
	local Variations = {}
	function Variations.sets_of(doc) return doc.variations end
	function Variations.make(draft, id, entries, opts)
		local doc = draft.d.doc
		doc.variations = doc.variations or {}
		local set = doc.variations[id]
		if not set then
			set = { current = 1, list = { { name = opts.original or "Original", original = true } } }
			doc.variations[id] = set
		end
		for _, e in entries do table.insert(set.list, { name = e.name, node = { fill = e.props.fill } }) end
		return set
	end

	-- A controller: providers as configured, jobs held for the test to finish.
	local ctl = { list = {}, statuses = {} }
	W.ctl = ctl
	function ctl.providers() return deep_copy(ctl.list) end
	function ctl.state() return { worker = true, localImage = #ctl.list > 0, providers = ctl.providers() } end
	function ctl.enqueue(args, onDone)
		if args.kind ~= "image" and args.kind ~= "svg" and args.kind ~= "stock" then return { error = "bad kind" } end
		local ticket = "t" .. (#W.enq + 1)
		table.insert(W.enq, { args = args, onDone = onDone, ticket = ticket })
		ctl.statuses[ticket] = "queued"
		return { ticket = ticket, status = "queued" }
	end
	function ctl.status(ticket)
		local s = ctl.statuses[ticket]
		if not s then return { error = "Unknown or expired ticket" } end
		return { ticket = ticket, status = s }
	end
	function ctl.cancel(ticket)
		ctl.statuses[ticket] = "cancelled"
		return { status = "cancelled" }
	end
	-- the worker answers job `i`
	function W.finish(i, payload, extra)
		local e = W.enq[i]
		ctl.statuses[e.ticket] = "generating"
		local res = e.onDone(payload, extra)
		ctl.statuses[e.ticket] = if res and res.status then res.status else "completed"
		return res
	end

	local Jobs = load(JOBS_SRC, "gen_jobs", {})({ get = Designs.kv_get, set = Designs.kv_set }, function() return W.t end)
	W.Jobs = Jobs
	local function exclusive(_did, fn, ...) return fn(...) end
	local env = { require = function(name)
		if name == "./designs" then return Designs
		elseif name == "./edit" then return Edit
		elseif name == "./images" then return Images
		elseif name == "./resolve" then return { walk = function() end }
		elseif name == "./util" then return U
		elseif name == "./svg_target" then return svgTarget
		elseif name == "./gen_jobs" then return function() return Jobs end
		elseif name == "./variations" then return Variations end
		error("unexpected require " .. name)
	end }
	local factory = load(GEN_SRC, "generation", env)
	W.tools = {}
	local z = { tool = function(t) W.tools[t.name] = t.run end }
	W.gen = factory(z, ctl, exclusive, function(...) table.insert(W.changed, { ... }) end,
		function(name, data) table.insert(W.events, { name = name, data = data }) end, { Jobs = Jobs, Variations = Variations })
	function W.act(args) return W.gen.action(args, "chat-1", "user") end
	return W
end

local LOCAL = {
	{ id = "flux", label = "FLUX schnell", kind = "image", hint = "fast", references = true },
	{ id = "sdxl", label = "SDXL", kind = "image", hint = "detailed" },
	{ id = "star", label = "StarVector", kind = "svg" },
	{ id = "studio", label = "Studio library", kind = "stock" },
}
local function scene(W)
	return W.design("d1", {
		{ id = "hero", type = "frame", name = "Hero", width = 1440, height = 800, fill = "#EEEEEE",
			children = { { id = "logo", type = "frame", name = "Logo", width = 400, height = 400 } } },
		{ id = "locked", type = "rectangle", width = 100, height = 100, locked = true },
		{ id = "rect", type = "rectangle", width = 300, height = 200 },
	})
end

-- ── providers and routes ──────────────────────────────────────────────────
test("pickers list local providers per kind with the agent route last; stock has no agent", function()
	local W = world()
	W.ctl.list = LOCAL
	local image = W.gen.providers("image")
	eq(#image, 3)
	eq(image[1].id, "flux")
	eq(image[1].route, "local")
	eq(image[3].id, "agent")
	eq(image[3].route, "agent")
	eq(#W.gen.providers("svg"), 2)
	eq(#W.gen.providers("stock"), 1)
	eq(W.gen.route("image").id, "flux")
	local none, why = world().gen.route("stock")
	eq(none, nil)
	eq(why, "No stock source is set up")
end)

test("the chosen model persists and wins while configured; an unknown one is refused", function()
	local W = world()
	W.ctl.list = LOCAL
	eq(W.act({ action = "prefs", kind = "image", model = "sdxl" }).selected.image, "sdxl")
	eq(W.gen.route("image").id, "sdxl")
	eq(W.kv["gen:prefs"].image, "sdxl")
	ok(string.find(W.act({ action = "prefs", kind = "image", model = "dalle" }).error, "Choose one of flux, sdxl, agent", 1, true))
	W.ctl.list = { LOCAL[1] }
	eq(W.gen.route("image").id, "flux", "falls back when the choice disappears")
	W.ctl.list = {}
	eq(W.gen.route("image").id, "agent", "without local models the agent route runs")
end)

-- ── a local image round trip ──────────────────────────────────────────────
test("a local image job keeps its brief and prior fill, applies once, one undo step", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	local r = W.act({ action = "submit", did = "d1", layer = "hero", kind = "image", prompt = "Jungle canopy at dawn" })
	eq(#r.jobs, 1)
	local job = r.jobs[1]
	eq(job.status, "queued")
	eq(job.provider, "flux")
	eq(job.providerLabel, "FLUX schnell")
	eq(job.prior.fill, "#EEEEEE")
	eq(W.enq[1].args.width, 1440)
	eq(W.enq[1].args.height, 800)
	eq(W.enq[1].args.prompt, "Jungle canopy at dawn")
	eq(W.act({ action = "list", did = "d1", layer = "hero" }).jobs[1].status, "queued")
	W.ctl.statuses.t1 = "generating"
	eq(W.act({ action = "list", did = "d1", layer = "hero" }).jobs[1].status, "generating", "status follows the controller")
	local res = W.finish(1, "PNG1")
	eq(res.status, "completed")
	eq(d.doc.children[1].fill.url, "media:kPNG1")
	eq(#W.commits, 1)
	eq(W.commits[1].label, "Generated image")
	local stored = W.Jobs.get("d1", job.id)
	eq(stored.status, "completed")
	eq(stored.applied, true)
	eq(stored.result.key, "kPNG1")
	eq(stored.ticket, nil)
	ok(#W.events > 0 and W.events[#W.events].name == "generation", "the window hears about it")
end)

test("restore brings back the previous fill as its own undo step", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	local job = W.act({ action = "submit", did = "d1", layer = "hero", prompt = "x" }).jobs[1]
	W.finish(1, "P")
	local r = W.act({ action = "restore", did = "d1", job = job.id })
	eq(r.error, nil)
	eq(d.doc.children[1].fill, "#EEEEEE")
	eq(W.commits[#W.commits].label, "Restore previous fill")
	eq(r.job.restored, true)
	-- and Use puts the generated image back, keeping what it replaced
	local u = W.act({ action = "use", did = "d1", job = job.id })
	eq(d.doc.children[1].fill.url, "media:kP")
	eq(u.job.prior.fill, "#EEEEEE")
end)

test("a layer edited while generating is a conflict that keeps the result for Use", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	local job = W.act({ action = "submit", did = "d1", layer = "hero", prompt = "x" }).jobs[1]
	d.doc.children[1].fill = "#FF0000"
	local res = W.finish(1, "P")
	eq(res.status, "conflict")
	eq(d.doc.children[1].fill, "#FF0000", "never painted over")
	local stored = W.Jobs.get("d1", job.id)
	eq(stored.result.url, "media:kP")
	W.act({ action = "use", did = "d1", job = job.id })
	eq(d.doc.children[1].fill.url, "media:kP")
	eq(W.Jobs.get("d1", job.id).prior.fill, "#FF0000")
end)

test("a newer request on the layer supersedes an older one", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	W.act({ action = "submit", did = "d1", layer = "hero", prompt = "old" })
	W.act({ action = "submit", did = "d1", layer = "hero", prompt = "new" })
	eq(W.finish(1, "OLD").status, "conflict")
	eq(W.finish(2, "NEW").status, "completed")
	eq(d.doc.children[1].fill.url, "media:kNEW")
end)

test("deleted and locked targets", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	eq(W.act({ action = "submit", did = "d1", layer = "locked", prompt = "x" }).error, "The target or its parent is locked")
	eq(W.act({ action = "submit", did = "d1", layer = "nope", prompt = "x" }).error, "The target layer no longer exists")
	eq(W.act({ action = "submit", did = "d1", layer = "rect", prompt = "  " }).error, "Describe what to generate")
	W.act({ action = "submit", did = "d1", layer = "rect", prompt = "x" })
	table.remove(d.doc.children, 3)
	local res = W.finish(1, "P")
	eq(res.status, "conflict")
	eq(res.error, "The target layer no longer exists")
end)

-- ── cancel, retry, iterate, discard ───────────────────────────────────────
test("cancel stops a queued job; retry runs the same brief again; discard drops it", function()
	local W = world()
	W.ctl.list = LOCAL
	scene(W)
	local job = W.act({ action = "submit", did = "d1", layer = "hero", prompt = "brief one", model = "sdxl" }).jobs[1]
	eq(W.act({ action = "discard", did = "d1", job = job.id }).error, "Cancel the request before discarding it")
	local c = W.act({ action = "cancel", did = "d1", job = job.id })
	eq(c.job.status, "cancelled")
	eq(W.ctl.statuses.t1, "cancelled")
	local r = W.act({ action = "retry", did = "d1", job = job.id })
	eq(r.jobs[1].prompt, "brief one")
	eq(r.jobs[1].provider, "sdxl", "same model")
	eq(r.jobs[1].parent, job.id)
	eq(W.Jobs.get("d1", job.id), nil, "a retried cancelled job is replaced")
	eq(W.act({ action = "retry", did = "d1", job = r.jobs[1].id }).error, "This request is still running. Cancel it first.")
	W.finish(2, "P")
	local it = W.act({ action = "iterate", did = "d1", job = r.jobs[1].id, prompt = "brief two, warmer" })
	eq(it.jobs[1].prompt, "brief two, warmer")
	eq(it.jobs[1].parent, r.jobs[1].id)
	ok(W.Jobs.get("d1", r.jobs[1].id), "a completed job stays when iterated")
	W.finish(3, "Q")
	eq(W.act({ action = "discard", did = "d1", job = r.jobs[1].id }).discarded, r.jobs[1].id)
	eq(W.act({ action = "clear", did = "d1" }).cleared, 1)
	eq(#W.Jobs.list("d1"), 0)
end)

test("a controller failure (worker error, timeout) shows on the job and can be retried", function()
	local W = world()
	W.ctl.list = LOCAL
	scene(W)
	local job = W.act({ action = "submit", did = "d1", layer = "hero", prompt = "x" }).jobs[1]
	W.ctl.statuses.t1 = "failed"
	eq(W.act({ action = "list", did = "d1" }).jobs[1].status, "failed")
	W.ctl.statuses.t1 = nil
	eq(#W.act({ action = "retry", did = "d1", job = job.id }).jobs, 1)
end)

test("jobs interrupted by a restart become failed with a reason", function()
	local W = world()
	W.ctl.list = LOCAL
	scene(W)
	W.act({ action = "submit", did = "d1", layer = "hero", prompt = "x" })
	-- a new service: the kv survives, the tickets don't
	local stored = W.kv["gen:jobs:d1"]
	local Jobs2 = load(JOBS_SRC, "gen_jobs", {})({ get = function(k) return deep_copy(W.kv[k]) end,
		set = function(k, v) W.kv[k] = deep_copy(v) end })
	ok(stored[1].status == "queued")
	local job = Jobs2.list("d1")[1]
	eq(job.status, "failed")
	ok(string.find(job.error, "restarted", 1, true))
	eq(W.kv["gen:jobs:d1"][1].status, "failed", "persisted")
end)

-- ── variants ──────────────────────────────────────────────────────────────
test("linked variants: the first result applies, later ones join a Variations set", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	local r = W.act({ action = "submit", did = "d1", layer = "hero", prompt = "x", variants = 3, seed = 10 })
	eq(#r.jobs, 3)
	eq(r.jobs[1].run, r.jobs[3].run)
	eq(W.enq[1].args.seed, 10)
	eq(W.enq[3].args.seed, 12)
	eq(r.jobs[2].variant, 2)
	eq(r.jobs[2].of, 3)
	eq(W.finish(2, "V2").status, "completed")
	eq(d.doc.children[1].fill.url, "media:kV2", "whichever arrives first is shown")
	eq(W.finish(1, "V1").status, "completed")
	eq(W.finish(3, "V3").status, "completed")
	local set = d.doc.variations.hero
	eq(#set.list, 3)
	eq(set.list[1].name, "Variant 1")
	eq(set.list[3].name, "Variant 3")
	eq(set.run, r.jobs[1].run)
	eq(d.doc.children[1].fill.url, "media:kV2", "the shown version stays")
end)

test("variants whose first result conflicted stay on their jobs", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	W.act({ action = "submit", did = "d1", layer = "hero", prompt = "x", variants = 2 })
	d.doc.children[1].fill = "#000000"
	eq(W.finish(1, "A").status, "conflict")
	eq(W.finish(2, "B").status, "conflict")
	eq(d.doc.variations, nil)
end)

test("the agent route takes no variants and waits for the agent", function()
	local W = world()
	scene(W)
	local r = W.act({ action = "submit", did = "d1", layer = "hero", prompt = "x", variants = 4 })
	eq(#r.jobs, 1)
	eq(r.jobs[1].status, "needs_agent")
	eq(r.jobs[1].tool, "design_media")
	eq(#W.enq, 0, "nothing is sent anywhere")
end)

-- ── agent fulfilment through design_media / design_svg ────────────────────
test("design_media on the target completes the waiting job", function()
	local W = world()
	local d = scene(W)
	local job = W.act({ action = "submit", did = "d1", layer = "hero", prompt = "x" }).jobs[1]
	local res = W.tools.design_media({ did = "d1", target = "hero", expectedVersion = d.version, base64 = "AG" }, { chat = "c" })
	eq(res.status, "completed")
	local stored = W.Jobs.get("d1", job.id)
	eq(stored.status, "completed")
	eq(stored.result.url, "media:kAG")
	eq(W.tools.design_media({ did = "d1", target = "hero", expectedVersion = 1, base64 = "AG" }).error,
		"Design changed. Re-read the target before applying.")
end)

-- ── svg ───────────────────────────────────────────────────────────────────
test("local SVG lands inside its frame; restore removes it; a changed frame keeps the SVG for Use", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	eq(W.act({ action = "submit", did = "d1", layer = "rect", kind = "svg", prompt = "x" }).error, "Use a frame as the SVG target")
	local job = W.act({ action = "submit", did = "d1", layer = "logo", kind = "svg", prompt = "Heron emblem" }).jobs[1]
	eq(job.provider, "star")
	eq(W.enq[1].args.kind, "svg")
	local res = W.finish(1, "<svg/>")
	eq(res.status, "completed")
	eq(W.commits[#W.commits].by, "user", "a job the person started is signed by them")
	eq(W.changed[#W.changed][3], "user")
	eq(W.svg_fx, false, "no agent effect")
	local logo = d.doc.children[1].children[1]
	eq(#logo.children, 1)
	eq(W.Jobs.get("d1", job.id).result.id, "svg-1")
	eq(W.act({ action = "restore", did = "d1", job = job.id }).error, nil)
	eq(#logo.children, 0)
	eq(W.commits[#W.commits].label, "Remove generated SVG")
	-- a second run while someone adds a layer to the frame
	local j2 = W.act({ action = "submit", did = "d1", layer = "logo", kind = "svg", prompt = "Heron emblem v2" }).jobs[1]
	table.insert(logo.children, { id = "manual", type = "rectangle" })
	eq(W.finish(2, "<svg>2</svg>").status, "conflict")
	eq(W.act({ action = "list", did = "d1", layer = "logo" }).jobs[2].hasPendingSvg, true)
	eq(W.act({ action = "use", did = "d1", job = j2.id }).error, nil)
	eq(#logo.children, 2)
	eq(W.svgs[#W.svgs].svg, "<svg>2</svg>")
end)

test("without an SVG generator the agent authors it and design_svg completes the job", function()
	local W = world()
	local d = scene(W)
	local job = W.act({ action = "submit", did = "d1", layer = "logo", kind = "svg", prompt = "x" }).jobs[1]
	eq(job.status, "needs_agent")
	eq(job.tool, "design_svg")
	local res = W.gen.targeted({ did = "d1", target = "logo", expectedVersion = d.version, svg = "<svg/>" }, { chat = "c" }, true)
	eq(res.error, nil)
	eq(W.Jobs.get("d1", job.id).status, "completed")
end)

-- ── stock ─────────────────────────────────────────────────────────────────
test("stock photos run only on request and keep their credit with the asset", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	local job = W.act({ action = "submit", did = "d1", layer = "rect", kind = "stock", prompt = "fern macro" }).jobs[1]
	eq(job.provider, "studio")
	eq(W.enq[1].args.kind, "stock")
	eq(W.enq[1].args.width, nil)
	eq(W.enq[1].args.references, nil)
	local credit = { photographer = "Kai Lee", license = "CC BY 4.0", source = "Studio archive" }
	eq(W.finish(1, "PH", { attribution = credit }).status, "completed")
	eq(W.commits[#W.commits].label, "Stock photo")
	eq(W.kv["gen:attr:kPH"].photographer, "Kai Lee")
	local listed = W.act({ action = "list", did = "d1", layer = "rect" })
	eq(listed.credit.license, "CC BY 4.0")
	eq(listed.layer.image, "kPH")
	eq(listed.jobs[1].attribution.photographer, "Kai Lee")
	local W2 = world()
	W2.design("d1", { { id = "r", type = "rectangle" } })
	eq(W2.act({ action = "submit", did = "d1", layer = "r", kind = "stock", prompt = "fern" }).error, "No stock source is set up")
end)

-- ── references and art direction ──────────────────────────────────────────
test("references and art direction are shared by a run and passed to models that take them", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	eq(W.act({ action = "references", did = "d1", add = "rect" }).error, "Select a layer with an image fill")
	d.doc.children[3].fill = { type = "image", url = "media:ref1", mode = "cover" }
	eq(#W.act({ action = "references", did = "d1", add = "rect" }).references, 1)
	eq(W.act({ action = "references", did = "d1", add = "rect" }).error, "Already a reference")
	eq(W.act({ action = "direction", did = "d1", text = "  Risograph, two inks, teal and coral  " }).direction, "Risograph, two inks, teal and coral")
	W.act({ action = "submit", did = "d1", layer = "hero", prompt = "Harbour", variants = 2 })
	eq(W.enq[1].args.prompt, "Harbour\n\nArt direction: Risograph, two inks, teal and coral")
	eq(W.enq[1].args.references[1], "B64ref1")
	eq(W.enq[2].args.references[1], "B64ref1")
	-- a model without reference support: none sent, with a note on the job
	local r = W.act({ action = "submit", did = "d1", layer = "hero", prompt = "Harbour", model = "sdxl" })
	eq(W.enq[3].args.references, nil)
	eq(r.jobs[1].note, "SDXL ignores reference images")
	-- switched off: not sent
	W.act({ action = "references", did = "d1", key = "ref1", on = false })
	W.act({ action = "submit", did = "d1", layer = "hero", prompt = "Harbour" })
	eq(W.enq[4].args.references, nil)
	W.act({ action = "references", did = "d1", key = "ref1", remove = true })
	eq(#W.Jobs.refs("d1"), 0)
	eq(W.act({ action = "submit", did = "d1", layer = "hero", prompt = string.rep("a", 990) }).error,
		"The brief and art direction are longer than 1000 characters")
end)

-- ── Generate from design_execute ──────────────────────────────────────────
test("design_execute's Generate requests carry job, run, ticket and tool", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	local draft = W.Edit.draft(d)
	draft.generation = {
		{ layer = "hero", prompt = "a", kind = "image", opts = { variants = 2, model = "sdxl" } },
		{ layer = "logo", prompt = "b", kind = "svg" },
		{ layer = "nope", prompt = "c", kind = "image" },
	}
	local out = W.gen.submit(d, draft, "chat-9")
	eq(out[1].error, nil)
	eq(out[1].status, "queued")
	eq(out[1].tool, "design_generate")
	eq(out[1].provider, "sdxl")
	eq(#out[1].variants, 2)
	ok(out[1].ticket and out[1].job and out[1].run)
	eq(out[2].provider, "star")
	eq(out[3].status, "failed")
	eq(out[3].error, "The target layer no longer exists")
	local st = W.gen.state("chat-9")
	eq(#st.recent, 3)
	eq(st.selected.image, "flux")
	eq(#st.providers.image, 3)
	eq(st.recent[1].kind, "svg")
end)

test("a result arriving after its controller ticket expired never edits", function()
	local W = world()
	W.ctl.list = LOCAL
	local d = scene(W)
	W.act({ action = "submit", did = "d1", layer = "hero", prompt = "x" })
	local e = W.enq[1]
	W.ctl.statuses[e.ticket] = "failed"
	local res = e.onDone("LATE")
	eq(res.status, "failed")
	eq(d.doc.children[1].fill, "#EEEEEE")
end)

print(`{passed} passed, {failures} failed`)
if failures > 0 then error("failures") end
