--!nonstrict
-- Agent SVG into an existing Frame (design_svg with did + target).
--
--   local put = require("./svg_target")
--   local res = put(d, args, chat, tell_changed)
--
-- Called by the service inside the Design's exclusive lock. args:
--   { did, target, expectedVersion, svg, name? }
-- The SVG goes through svg.fromSvg as editable native layers, wrapped in one
-- clipped Frame that is added as the target Frame's last child (nothing
-- already there is replaced or renumbered). The wrapper is scaled to fit the
-- target's laid-out box (inside its padding), keeping the SVG's aspect
-- ratio, and centred. Scaling is done by the converter itself (the root
-- <svg> is given the fitted width and height), so strokes, text and
-- gradients stay native and editable. One undo step of its own.
--
-- Returns { did, version, target, id, name, x, y, width, height, scale,
-- warnings } or { error, version, did }.
--
-- deps (tests): { Edit, Designs, Svg, AgentFx } instead of the siblings.

local MAX_SVG = 8 * 1024 * 1024
local VIEWBOX_BAD = "a viewBox it couldn't read was ignored"

local function lazy(deps: any?): any
	deps = if type(deps) == "table" then deps else {}
	local out = {}
	out.Edit = deps.Edit or require("./edit")
	out.Designs = deps.Designs or require("./designs")
	out.Svg = deps.Svg or require("./svg")
	if deps.AgentFx ~= nil then
		out.AgentFx = deps.AgentFx
	else
		local ok, m = pcall(function()
			return require("./agent_fx")
		end)
		out.AgentFx = if ok then m else false
	end
	return out
end

local function finite(v: any): boolean
	return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

local function fmt(v: number): string
	local s = string.format("%.4f", v)
	s = string.gsub(s, "0+$", "")
	s = string.gsub(s, "%.$", "")
	return s
end

local function message_of(e: any): string
	if type(e) == "table" and e.draft_error then
		return tostring(e.draft_error)
	end
	return tostring(e)
end

-- ── the root <svg> start tag ─────────────────────────────────────────────

-- Where the root element's start tag is: (start, stop) of "<svg … >", or nil.
-- Skips the BOM, whitespace, <?…?>, comments and a DOCTYPE (with its
-- internal subset) before it.
local function root_tag(text: string): (number?, number?)
	local i = 1
	if string.sub(text, 1, 3) == "\239\187\191" then
		i = 4
	end
	local n = #text
	while i <= n do
		local s = string.find(text, "%S", i)
		if not s then
			return nil
		end
		i = s
		if string.sub(text, i, i + 1) == "<?" then
			local e = string.find(text, "?>", i + 2, true)
			if not e then
				return nil
			end
			i = e + 2
		elseif string.sub(text, i, i + 3) == "<!--" then
			local e = string.find(text, "-->", i + 4, true)
			if not e then
				return nil
			end
			i = e + 3
		elseif string.upper(string.sub(text, i, i + 8)) == "<!DOCTYPE" then
			local j, depth, q = i + 9, 0, nil
			while j <= n do
				local c = string.sub(text, j, j)
				if q then
					if c == q then
						q = nil
					end
				elseif c == '"' or c == "'" then
					q = c
				elseif c == "[" then
					depth += 1
				elseif c == "]" then
					depth -= 1
				elseif c == ">" and depth <= 0 then
					break
				end
				j += 1
			end
			if j > n then
				return nil
			end
			i = j + 1
		elseif string.sub(text, i, i) == "<" then
			local name = string.match(text, "^<([%w_:%.%-]+)", i)
			if not name or not (name == "svg" or string.match(name, ":svg$")) then
				return nil
			end
			local j, q = i + 1 + #name, nil
			while j <= n do
				local c = string.sub(text, j, j)
				if q then
					if c == q then
						q = nil
					end
				elseif c == '"' or c == "'" then
					q = c
				elseif c == ">" then
					return i, j
				end
				j += 1
			end
			return nil
		else
			return nil
		end
	end
	return nil
end

-- The SVG with its root's width and height set to w, h, and a viewBox of
-- `vb` when it has none (or `replace`: one it couldn't read), or nil when
-- the root tag can't be rewritten safely.
local function resized(text: string, w: number, h: number, vb: string, replace: boolean): string?
	local s, e = root_tag(text)
	if not s then
		return nil
	end
	local tag = string.sub(text, s, e)
	local name = string.match(tag, "^<([%w_:%.%-]+)")
	local body = string.sub(tag, 2 + #name, -2)
	local closing = ""
	if string.match(body, "/%s*$") then
		closing = "/"
		body = string.gsub(body, "/%s*$", "")
	end
	local attrs, rest = {}, body
	local has_vb = false
	for an, q, value in string.gmatch(body, "([%w_:%.%-]+)%s*=%s*([\"'])(.-)%2") do
		local plain = string.match(an, ":(.+)$") or an
		if an == "viewBox" then
			has_vb = true
		end
		if not (plain == "width" or plain == "height" or (an == "viewBox" and replace)) then
			table.insert(attrs, an .. "=" .. q .. value .. q)
		end
	end
	-- everything in the tag must have been an attribute
	rest = string.gsub(rest, "([%w_:%.%-]+)%s*=%s*([\"'])(.-)%2", "")
	if string.find(rest, "%S") then
		return nil
	end
	table.insert(attrs, `width="{fmt(w)}"`)
	table.insert(attrs, `height="{fmt(h)}"`)
	if replace or not has_vb then
		table.insert(attrs, `viewBox="{vb}"`)
	end
	local out = "<" .. name .. " " .. table.concat(attrs, " ") .. closing .. ">"
	return string.sub(text, 1, s - 1) .. out .. string.sub(text, e + 1)
end

-- ── the target ───────────────────────────────────────────────────────────

local function find_box(roots: { any }, id: string): any?
	local stack = {}
	for _, r in roots do
		table.insert(stack, r)
	end
	while #stack > 0 do
		local n = table.remove(stack)
		if type(n) == "table" then
			if n.id == id then
				return n.__box
			end
			for _, c in (if type(n.children) == "table" then n.children else {}) do
				table.insert(stack, c)
			end
		end
	end
	return nil
end

local function padding_of(p: any): (number, number, number, number)
	local t, r, b, l = 0, 0, 0, 0
	if type(p) == "number" then
		t, r, b, l = p, p, p, p
	elseif type(p) == "table" then
		if #p == 1 then
			t, r, b, l = p[1], p[1], p[1], p[1]
		elseif #p == 2 then
			t, b, l, r = p[1], p[1], p[2], p[2]
		elseif #p == 4 then
			t, r, b, l = p[1], p[2], p[3], p[4]
		end
	end
	local function n(v)
		return if finite(v) and v > 0 then v else 0
	end
	return n(t), n(r), n(b), n(l)
end

-- The target Frame's size: laid out (fill / fit sizes measured), else as
-- written.
local function size_of(draft: any, node: any): (number?, number?)
	local ok, roots = pcall(draft.laid_out, draft, node.id)
	if ok and type(roots) == "table" then
		local b = find_box(roots, node.id)
		if b and finite(b.w) and finite(b.h) then
			return b.w, b.h
		end
	end
	local w = if finite(node.width) then node.width else nil
	local h = if finite(node.height) then node.height else nil
	return w, h
end

-- ── the call ─────────────────────────────────────────────────────────────

return function(d: any, args: any, chat: string?, tell_changed: any?, deps: any?): any
	local version = if type(d) == "table" then d.version else nil
	local did = if type(d) == "table" then d.did else nil
	local function bad(msg: string): any
		return { error = msg, version = version, did = did }
	end
	if type(d) ~= "table" or type(d.doc) ~= "table" then
		return bad("no Design to put the SVG in")
	end
	if type(args) ~= "table" then
		return bad("design_svg takes { did, target, expectedVersion, svg }")
	end
	if type(args.target) ~= "string" or args.target == "" then
		return bad("needs target: the id of the Frame to put the SVG in")
	end
	if args.expectedVersion == nil then
		return bad("needs expectedVersion: the Design's version from design_state")
	end
	if args.expectedVersion ~= d.version then
		return bad("Design changed. Read state and rebase this edit.")
	end
	if type(args.svg) ~= "string" or string.find(args.svg, "%S") == nil then
		return bad("needs svg: the SVG markup as text")
	end
	if #args.svg > MAX_SVG then
		return bad(`the SVG is larger than {MAX_SVG // (1024 * 1024)} MB`)
	end
	if args.name ~= nil and type(args.name) ~= "string" then
		return bad("name must be text")
	end

	local okd, D = pcall(lazy, deps)
	if not okd then
		return bad("Design Lab couldn't load the SVG importer: " .. tostring(D))
	end
	local Edit, Designs, Svg = D.Edit, D.Designs, D.Svg

	local target = args.target
	if string.find(target, "/", 1, true) then
		return bad(`"{target}" is inside an Instance: change its Component, or pick a Frame of your own`)
	end
	local okdr, draft = pcall(Edit.draft, d)
	if not okdr then
		return bad("couldn't read the Design: " .. message_of(draft))
	end
	local f = draft:find(target)
	if not f then
		return bad(`no layer "{target}" in this Design`)
	end
	local node = f.node
	if node.type ~= "frame" then
		return bad(`"{target}" is a {tostring(node.type)}, which holds no children: pick a Frame`)
	end
	local p = f
	while p do
		if p.node.locked == true then
			local who = if p.node == node then "it is locked" else `it is inside the locked "{tostring(p.node.name or p.node.id)}"`
			return bad(`"{tostring(node.name or target)}" can't take the SVG: {who}`)
		end
		p = if p.parent then draft:find(p.parent.id) else nil
	end

	local W, H = size_of(draft, node)
	if not W or not H or W <= 0 or H <= 0 then
		return bad(`"{tostring(node.name or target)}" has no area to put the SVG in`)
	end
	local pt, pr, pb, pl = padding_of(node.padding)
	local ax, ay, aw, ah = pl, pt, W - pl - pr, H - pt - pb
	if aw <= 0 or ah <= 0 then
		ax, ay, aw, ah = 0, 0, W, H
	end

	-- 1. its own size, and whether it converts at all
	local name = if type(args.name) == "string" and string.find(args.name, "%S") then args.name else nil
	local first, w1 = Svg.fromSvg(args.svg, { name = name })
	if not first then
		return bad(w1[1] or "the SVG couldn't be read")
	end
	local natural = first.children and first.children[1]
	if type(natural) ~= "table" or not finite(natural.width) or not finite(natural.height) or natural.width <= 0 or natural.height <= 0 then
		return bad("the SVG has no size to fit")
	end
	if type(natural.children) ~= "table" or #natural.children == 0 then
		return bad("the SVG has nothing Design Lab can draw")
	end
	local nw, nh = natural.width, natural.height
	local k = math.min(aw / nw, ah / nh)
	local fw, fh = nw * k, nh * k
	local x, y = ax + (aw - fw) / 2, ay + (ah - fh) / 2

	-- 2. again at the fitted size, so the converter scales natively
	local warnings = {}
	local doc, w2 = nil, nil
	local vb_bad = false
	for _, m in w1 do
		if m == VIEWBOX_BAD then
			vb_bad = true
		end
	end
	local text = resized(args.svg, fw, fh, `0 0 {fmt(nw)} {fmt(nh)}`, vb_bad)
	if text then
		doc, w2 = Svg.fromSvg(text, { name = name, x = x, y = y })
		local top = doc and doc.children and doc.children[1]
		if top and (math.abs(top.width - fw) > 0.5 or math.abs(top.height - fh) > 0.5) then
			doc = nil
		end
	end
	if not doc then
		-- unscaled, still clipped to its own box; say so
		doc, w2 = Svg.fromSvg(args.svg, { name = name, x = x, y = y })
		if not doc then
			return bad(w2[1] or "the SVG couldn't be read")
		end
		local top = doc.children[1]
		top.x, top.y = ax + (aw - nw) / 2, ay + (ah - nh) / 2
		k = 1
		table.insert(warnings, "the SVG couldn't be scaled to the Frame; it was added at its own size")
	end
	for _, m in w2 or {} do
		if m ~= VIEWBOX_BAD then
			table.insert(warnings, m)
		end
	end
	if vb_bad then
		table.insert(warnings, VIEWBOX_BAD)
	end
	local wrapper = doc.children[1]
	if node.layout == "horizontal" or node.layout == "vertical" then
		wrapper.absolute = true
	end

	-- 3. into the Frame, as one undo step
	local okins, id = pcall(draft.insert, draft, target, wrapper)
	if not okins then
		pcall(Designs.rollback, d)
		return bad("the SVG couldn't be added: " .. message_of(id))
	end
	local okfin, efin = pcall(draft.finish, draft)
	if not okfin then
		pcall(Designs.rollback, d)
		return bad("the SVG couldn't be added: " .. message_of(efin))
	end
	for _, wn in draft.warnings or {} do
		if type(wn) == "table" and wn.message then
			table.insert(warnings, tostring(wn.message))
		elseif type(wn) == "string" then
			table.insert(warnings, wn)
		end
	end
	local label = "SVG " .. tostring(wrapper.name or "SVG")
	local okc, c = pcall(Designs.commit, d, label, "agent", chat)
	if not okc then
		pcall(Designs.rollback, d)
		return bad("the SVG couldn't be saved: " .. message_of(c))
	end
	local made = {}
	for _, m in draft.created or {} do
		if type(m) == "table" and type(m.id) == "string" then
			table.insert(made, m.id)
		end
	end
	if c and type(tell_changed) == "function" then
		local fx = nil
		if D.AgentFx then
			local okfx, list = pcall(D.AgentFx.changes, draft, 64)
			fx = if okfx then list else nil
		end
		pcall(tell_changed, d, c, "agent", label, chat, { id }, nil, fx)
	end
	return {
		did = d.did,
		version = d.version,
		target = target,
		id = id,
		name = wrapper.name,
		x = wrapper.x,
		y = wrapper.y,
		width = wrapper.width,
		height = wrapper.height,
		scale = k,
		layers = #made,
		warnings = if #warnings > 0 then warnings else nil,
	}
end
