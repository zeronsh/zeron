--!strict
-- Shader effects in HTML (lane 23, reports/shader-html.md).
--
-- Export.html writes document nodes. A shader effect's output layer
-- (engine/lab_shader.luau scene, `fxo`) has no node of its own, so it never
-- reaches the HTML writer. lab_shader.html_items hands Export.html's scene
-- items here first.
--
-- M.items(items, opts) returns a new list and leaves the given one as it is
-- (the board may hold it):
-- * every output layer is left out, and ancestors' `n` count one fewer;
-- * a source whose still is current becomes one item under its own id and
--   layout (box, parent, place in the flow, sizes, opacity once). The item
--   shows the still and holds nothing: no children, strokes or effects.
--   That is exactly the board's look with a still (draw skips the subtree).
--   The still covers the layer's upright box in canvas units (turned inside
--   that box), so the item's own turn and flips give way to one matrix
--   (`p23m`, written by the export patch) that lays the item's box onto
--   that upright box from its parent's frame;
-- * a source without a current still keeps its subtree as it is (its plain
--   content), and gets a note: "missing" (no still), "stale" (drawn for
--   another look, size, turn or stack) or "unavailable" (the exporter can't
--   place it).
--
-- Where the still comes from: the effect's still url, as written in the
-- document ("lab:custom/<key>.<picture>-<sig>", the source's first enabled
-- shader effect's `labStill`). It is written to the page as it is, as fill
-- stills are (the scene keeps lane 12's sizes only, so no `img:` key reaches
-- the CSS); the exporter's caller resolves it like any other `lab:` picture.
-- It counts only when
-- * its signature is the output's current one (lab_shader.sig_of_url ==
--   lab_shader.still_sig(<output live id>)), else "stale";
-- * the Design links it to a stored picture (Images.links(Designs.did_of(doc))),
--   else "missing". Outside the service, where there are no links, the
--   signature alone decides.
-- The url and links come from the document Export.html was given (M.begin,
-- called by the export patch), or from opts.shaderStills = { [id] = url }
-- and opts.shaderLinks = { [url] = "img:<key>" } when a caller has them.
--
-- Notes: opts.shaderHtml = { flat = { [id] = url }, kept = { [id] = { name, reason } } }
-- (the same table across Export.html's calls with these opts).

local M = {}

-- Set by the export patch (parity/p23_slides_html.py) when element() writes
-- an item's `p23m` matrix in place of its turn and flips. Without it only
-- stills that need no matrix are written.
M.MATRIX = false

local EPS = 1e-6

type Mat = { number }

local function mul(m: Mat, n: Mat): Mat
	return {
		m[1] * n[1] + m[3] * n[2],
		m[2] * n[1] + m[4] * n[2],
		m[1] * n[3] + m[3] * n[4],
		m[2] * n[3] + m[4] * n[4],
		m[1] * n[5] + m[3] * n[6] + m[5],
		m[2] * n[5] + m[4] * n[6] + m[6],
	}
end

local function inv(m: Mat): Mat?
	local det = m[1] * m[4] - m[2] * m[3]
	if math.abs(det) < 1e-12 then
		return nil
	end
	local a, b, c, d = m[4] / det, -m[2] / det, -m[3] / det, m[1] / det
	return { a, b, c, d, -(a * m[5] + c * m[6]), -(b * m[5] + d * m[6]) }
end

local function num(v: number): string
	local r = math.floor(v * 10000 + 0.5) / 10000
	if r == 0 then
		return "0"
	end
	return if r == math.floor(r) then tostring(math.floor(r)) else tostring(r)
end

-- An item's map from its own frame to canvas units (engine/scene.luau `xf`).
local function frame_of(it: any): Mat
	local xf = it.xf
	if type(xf) == "table" then
		return { xf.a, xf.b, xf.c, xf.d, xf.e, xf.f }
	end
	local b = it.box or {}
	return { 1, 0, 0, 1, b.x or 0, b.y or 0 }
end

local function identity(m: Mat): boolean
	return math.abs(m[1] - 1) < EPS and math.abs(m[2]) < EPS and math.abs(m[3]) < EPS
		and math.abs(m[4] - 1) < EPS and math.abs(m[5]) < 1e-3 and math.abs(m[6]) < 1e-3
end

local function shader(): any?
	local ok, S = pcall(function()
		return require("./lab_shader")
	end)
	return if ok and type(S) == "table" then S else nil
end

-- The document Export.html is writing (M.begin), its stills and links found
-- once, when an output layer needs them.
local ctx: any = nil

function M.begin(doc: any, opts: any)
	ctx = { doc = doc, opts = opts }
end

local function list(v: any): { any }
	if type(v) ~= "table" then
		return {}
	end
	return if v.type ~= nil then { v } else v
end

-- Node id -> its first enabled shader effect's still url, over the resolved
-- roots (the ids the scene's items carry, instances' layers included).
local function stills_of(doc: any): { [string]: string }
	local out = {}
	local ok, roots = pcall(function()
		return require("./resolve").new(doc):roots(doc)
	end)
	if not ok or type(roots) ~= "table" then
		roots = list(doc and doc.children)
	end
	local function walk(n: any, depth: number)
		if type(n) ~= "table" or depth > 200 then
			return
		end
		if type(n.id) == "string" and out[n.id] == nil then
			for _, e in list(n.effect) do
				if type(e) == "table" and e.type == "shader" and e.enabled ~= false then
					if type(e.labStill) == "string" then
						out[n.id] = e.labStill
					end
					break
				end
			end
		end
		for _, c in list(n.children) do
			walk(c, depth + 1)
		end
	end
	for _, r in roots do
		walk(r, 0)
	end
	-- (then every layer as written, components' members included: a variant
	-- state the default resolve doesn't show finds its layer by its own id)
	walk({ children = doc and doc.children }, 0)
	return out
end

-- A layer's still url: by its id, else (a layer inside an Instance,
-- "<instance>/<layer>") by the component layer's own id. The signature
-- check still decides whether it is the one for this look.
local function url_of(stills: { [string]: string }, id: string): string?
	local url = stills[id]
	if url == nil then
		local own = string.match(id, "([^/]+)$")
		url = if own and own ~= id then stills[own] else nil
	end
	return url
end

local function links_of(doc: any): any?
	local ok, links = pcall(function()
		local did = require("./designs").did_of(doc)
		return if did then require("./images").links(did) else nil
	end)
	return if ok and type(links) == "table" then links else nil
end

local function context(o: any): any
	if ctx and ctx.opts == o and ctx.doc ~= nil then
		if ctx.stills == nil then
			ctx.stills = stills_of(ctx.doc)
			ctx.links = links_of(ctx.doc) or false
		end
		return ctx
	end
	return { stills = {}, links = false }
end

-- The still for an output layer: (url, nil) or (nil, reason).
local function still_for(out: any, source: any, o: any, S: any?): (string?, string?)
	local c = context(o)
	local url = if type(o.shaderStills) == "table" then o.shaderStills[source.id] else nil
	if type(url) ~= "string" then
		url = url_of(c.stills, source.id)
	end
	if type(url) ~= "string" or url == "" then
		return nil, "missing"
	end
	local live = out.fill and out.fill[1] and out.fill[1].live
	if not S or type(S.sig_of_url) ~= "function" or type(S.still_sig) ~= "function" or type(live) ~= "string" then
		return nil, "unavailable"
	end
	local sig = S.sig_of_url(url)
	if sig == nil or sig ~= S.still_sig(live) then
		return nil, "stale"
	end
	local links = if type(o.shaderLinks) == "table" then o.shaderLinks else c.links
	if type(links) == "table" and type(links[url]) ~= "string" then
		return nil, "missing"
	end
	return url, nil
end

-- The matrix that lays `it`'s box onto the output's upright box, from the
-- frame its element sits in (its parent's, moved to its place); nil when
-- none is needed, false when it can't be had.
local function placement(it: any, parent: any?, box: any): (string | boolean)?
	local b = it.box
	if type(b) ~= "table" or type(box) ~= "table" or (b.w or 0) < EPS or (b.h or 0) < EPS then
		return false
	end
	local at: Mat
	if parent and type(parent.box) == "table" then
		at = mul(frame_of(parent), { 1, 0, 0, 1, b.x - parent.box.x, b.y - parent.box.y })
	else
		at = { 1, 0, 0, 1, b.x, b.y }
	end
	local back = inv(at)
	if not back then
		return false
	end
	local m = mul(back, { box.w / b.w, 0, 0, box.h / b.h, box.x, box.y })
	-- (its own turn or flips, which the exporter would write again: a matrix
	-- even when the still sits exactly on its box)
	local own = mul(back, frame_of(it))
	own[5], own[6] = 0, 0
	if identity(m) and identity(own) then
		return nil
	end
	return `matrix({num(m[1])}, {num(m[2])}, {num(m[3])}, {num(m[4])}, {num(m[5])}, {num(m[6])})`
end

local function strip_shader_fx(fx: any): any
	if type(fx) ~= "table" then
		return fx
	end
	local keep, gone = {}, false
	for _, e in fx do
		if type(e) == "table" and e.k == "shader" then
			gone = true
		else
			table.insert(keep, e)
		end
	end
	if not gone then
		return fx
	end
	return if #keep > 0 then keep else nil
end

local function note(opts: any, id: string, name: any, reason: string?, src: string?)
	if type(opts) ~= "table" then
		return
	end
	local h = opts.shaderHtml
	if type(h) ~= "table" then
		h = { flat = {}, kept = {} }
		opts.shaderHtml = h
	end
	if src then
		h.flat[id] = src
		h.kept[id] = nil
	elseif h.flat[id] == nil then
		h.kept[id] = { name = if type(name) == "string" then name else id, reason = reason }
	end
end

function M.items(items: { any }, opts: any?): { any }
	local o: any = if type(opts) == "table" then opts else {}
	local any = false
	for _, it in items do
		if it.fxo ~= nil or it.fxl ~= nil then
			any = true
			break
		end
	end
	if not any then
		return items
	end
	local S = shader()
	local by_fxo: { [string]: any } = {}
	for _, it in items do
		if it.fxo ~= nil and by_fxo[it.fxo] == nil then
			by_fxo[it.fxo] = it
		end
	end
	local out: { any } = {}
	local by_id: { [string]: any } = {}
	local function walk(i: number, stop: number)
		while i < stop do
			local it = items[i]
			local n = it.n or 0
			if it.fxo ~= nil then
				i += n + 1
				continue
			end
			local parent = if it.p ~= nil then by_id[it.p] else nil
			local output = items[i + n + 1]
			if not (output and output.fxo == it.id) then
				output = if it.fxl ~= nil then by_fxo[it.id] else nil
			end
			local src, why, m = nil, nil, nil
			if output then
				src, why = still_for(output, it, o, S)
				if src then
					m = placement(it, parent, output.box)
					if m == false or (m ~= nil and not M.MATRIX) then
						src, why, m = nil, "unavailable", nil
					end
				end
			end
			local copy = it
			local changed = it.fxl ~= nil or it.fxs ~= nil or it.fxu ~= nil
			local fx = strip_shader_fx(it.fx)
			if fx ~= it.fx then
				changed = true
			end
			if changed or src then
				copy = table.clone(it)
				copy.fxl, copy.fxs, copy.fxu = nil, nil, nil
				copy.fx = fx
			end
			table.insert(out, copy)
			by_id[it.id] = it
			local at = #out
			if src then
				-- one picture under the layer's own id: the board's look with a still
				copy.t = "frame"
				copy.n = 0
				copy.fill = { { k = "image", src = src, mode = "stretch" } }
				copy.stroke, copy.fx, copy.text, copy.icon = nil, nil, nil, nil
				copy.lay, copy.clip, copy.ovf = nil, nil, nil
				copy.shape = { k = "rect", r = { 0, 0, 0, 0 } }
				copy.labFlat = src
				if m then
					copy.p23m = m
					copy.rot = nil
				end
				note(o, it.id, it.name, nil, src)
			else
				if output then
					note(o, it.id, it.name, why or "missing", nil)
				end
				walk(i + 1, i + n + 1)
				local kept = #out - at
				if kept ~= n then
					if copy == it then
						copy = table.clone(it)
						out[at] = copy
								end
					copy.n = kept
				end
			end
			i += n + 1
		end
	end
	walk(1, #items + 1)
	return out
end

-- The notes Export.html's calls left in `opts`, sorted: flat = { {id, src} },
-- kept = { {id, name, reason} }.
function M.notes(opts: any): any
	local h = type(opts) == "table" and opts.shaderHtml
	local flat, kept = {}, {}
	if type(h) == "table" then
		for id, src in h.flat do
			table.insert(flat, { id = id, src = src })
		end
		for id, k in h.kept do
			table.insert(kept, { id = id, name = k.name, reason = k.reason })
		end
	end
	table.sort(flat, function(a, b)
		return a.id < b.id
	end)
	table.sort(kept, function(a, b)
		return a.id < b.id
	end)
	return { flat = flat, kept = kept }
end

return M
