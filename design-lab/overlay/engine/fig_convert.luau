--!nocheck
-- Figma scene (decoded NodeChanges) to a version 2.26 document, ported from
-- the reference editor's importer and extended. Every node keeps its Figma id; a report
-- lists what changed or was left out.
local M = {}

local fmt = string.format
local sqrt, atan2, cos, sin, abs, pi = math.sqrt, math.atan2, math.cos, math.sin, math.abs, math.pi

-- Only these NodeChange fields are decoded (the rest of a large file is skipped).
M.WANT = { NodeChange = {} }
for _, k in {
	"guid", "parentIndex", "type", "name", "visible", "opacity", "blendMode", "size", "transform", "fillPaints",
	"strokePaints", "strokeWeight", "strokeAlign", "strokeJoin", "strokeCap", "dashPattern", "effects", "cornerRadius",
	"rectangleTopLeftCornerRadius", "rectangleTopRightCornerRadius", "rectangleBottomLeftCornerRadius",
	"rectangleBottomRightCornerRadius", "frameMaskDisabled", "resizeToFit", "stackMode", "stackSpacing",
	"stackHorizontalPadding", "stackVerticalPadding", "stackPaddingRight", "stackPaddingBottom",
	"stackPrimaryAlignItems", "stackCounterAlignItems", "stackPrimarySizing", "stackCounterSizing",
	"stackChildPrimaryGrow", "stackChildAlignSelf", "stackPositioning", "bordersTakeSpace", "textData", "fontName",
	"fontSize", "letterSpacing", "lineHeight", "textAlignHorizontal", "textAlignVertical", "textAutoResize",
	"textDecoration", "textCase", "paragraphSpacing", "vectorData", "fillGeometry", "arcData", "count", "symbolData",
	"overriddenSymbolID", "derivedSymbolData", "styleIdForFill", "styleIdForStrokeFill", "styleIdForText",
	"styleIdForEffect", "styleType", "key", "mask", "guidPath", "overrideKey", "borderStrokeWeightsIndependent",
	"borderTopWeight", "borderRightWeight", "borderBottomWeight", "borderLeftWeight", "componentPropAssignments",
	"componentPropRefs", "parameterConsumptionMap", "variableConsumptionMap", "variableModeBySetMap",
	"variableSetID", "variableSetModes", "variableDataValues", "variableResolvedType", "styleOverrideTable",
	"isStateGroup", "componentKey", "cornerSmoothing", "styleID", "stackWrap", "stackCounterSpacing", "fontVariations",
} do
	M.WANT.NodeChange[k] = true
end

local function gid(g): string?
	if type(g) ~= "table" or g.sessionID == nil or g.localID == nil then
		return nil
	end
	if g.sessionID == 0xFFFFFFFF or g.localID == 0xFFFFFFFF then
		return nil
	end
	return g.sessionID .. ":" .. g.localID
end
M.gid = gid

local function sameGuid(a, b)
	return a and b and a.sessionID == b.sessionID and a.localID == b.localID
end

local function styleKey(ref)
	if type(ref) ~= "table" then
		return nil
	end
	if type(ref.assetRef) == "table" and type(ref.assetRef.key) == "string" and ref.assetRef.key ~= "" then
		return ref.assetRef.key
	end
	return gid(ref.guid)
end

local function deep(v)
	if type(v) ~= "table" then
		return v
	end
	local o = {}
	for k, x in v do
		o[k] = deep(x)
	end
	return o
end

local function num(v: number): string
	if v ~= v or v == math.huge or v == -math.huge then
		return "0"
	end
	local r = math.floor(v * 1000 + 0.5) / 1000
	if r == math.floor(r) then
		return fmt("%d", r)
	end
	local s = fmt("%.3f", r):gsub("0+$", "")
	return s
end
M.num = num

local function round(v, places)
	local p = 10 ^ (places or 4)
	return math.floor(v * p + 0.5) / p
end

local function hex2(v)
	return fmt("%02x", math.clamp(math.floor(v * 255 + 0.5), 0, 255))
end

local function colorHex(c, alphaScale): string?
	if type(c) ~= "table" then
		return nil
	end
	return "#" .. hex2(c.r or 0) .. hex2(c.g or 0) .. hex2(c.b or 0) .. hex2((c.a or 1) * (alphaScale or 1))
end
M.colorHex = colorHex

local BLEND = {
	DARKEN = "darken", MULTIPLY = "multiply", LINEAR_BURN = "linearBurn", COLOR_BURN = "colorBurn",
	LIGHTEN = "light", SCREEN = "screen", LINEAR_DODGE = "linearDodge", COLOR_DODGE = "colorDodge",
	OVERLAY = "overlay", SOFT_LIGHT = "softLight", HARD_LIGHT = "hardLight", DIFFERENCE = "difference",
	EXCLUSION = "exclusion", HUE = "hue", SATURATION = "saturation", COLOR = "color", LUMINOSITY = "luminosity",
}

-- ── affine helpers ([a b c d tx ty] maps (x, y) to (a x + c y + tx, b x + d y + ty)) ──
local function mat(t)
	return { t.m00 or 1, t.m10 or 0, t.m01 or 0, t.m11 or 1, t.m02 or 0, t.m12 or 0 }
end
local function invert(m)
	local a, b, c, d, tx, ty = m[1], m[2], m[3], m[4], m[5], m[6]
	local det = a * d - b * c
	if abs(det) < 1e-12 then
		return nil
	end
	return { d / det, -b / det, -c / det, a / det, (c * ty - d * tx) / det, (b * tx - a * ty) / det }
end
local function apply(m, x, y)
	return m[1] * x + m[3] * y + m[5], m[2] * x + m[4] * y + m[6]
end
local function mul(m, n) -- m after n
	return {
		m[1] * n[1] + m[3] * n[2], m[2] * n[1] + m[4] * n[2],
		m[1] * n[3] + m[3] * n[4], m[2] * n[3] + m[4] * n[4],
		m[1] * n[5] + m[3] * n[6] + m[5], m[2] * n[5] + m[4] * n[6] + m[6],
	}
end
M._invert, M._apply = invert, apply

-- ── scene index ─────────────────────────────────────────────────────────
-- message = { nodeChanges, blobs } → ctx with the tree, styles and pages.
function M.prepare(message, yield)
	local changes = message.nodeChanges
	if type(changes) ~= "table" or #changes == 0 then
		error("bad_file: the file holds no layers", 0)
	end
	local nodes = {}
	for i, nc in changes do
		local id = gid(nc.guid)
		if id then
			nodes[id] = { props = nc, children = nil, parent = nil }
		end
		if yield and i % 5000 == 0 then
			yield()
		end
	end
	for _, n in nodes do
		local pi = n.props.parentIndex
		local parent = pi and nodes[gid(pi.guid) or ""]
		if parent then
			parent.children = parent.children or {}
			table.insert(parent.children, n)
			n.parent = parent
		end
	end
	local function pos(n)
		local p = n.props.parentIndex
		return p and p.position or ""
	end
	for _, n in nodes do
		if n.children then
			table.sort(n.children, function(a, b)
				return pos(a) < pos(b)
			end)
		end
	end
	local root = nodes["0:0"]
	if not root then
		for _, n in nodes do
			if n.props.type == "DOCUMENT" then
				root = n
				break
			end
		end
	end
	if not root or not root.children then
		error("bad_file: the file has no document root", 0)
	end
	local ctx = {
		nodes = nodes, blobs = message.blobs or {}, root = root, styles = {}, variables = {}, defaultModes = {},
		pages = {}, hidden = {},
		-- a file's own key; pasteFileKey in a saved file names where a paste came from
		originKey = message.originFileKey ~= "" and message.originFileKey or nil,
		pasteKey = message.pasteFileKey ~= "" and message.pasteFileKey or nil,
	}
	for _, c in root.children do
		if c.props.type == "CANVAS" or c.props.type == nil then
			if c.props.visible == false then
				table.insert(ctx.hidden, c)
			else
				table.insert(ctx.pages, c)
			end
		end
	end
	for _, nc in changes do
		if nc.type == "VARIABLE_SET" and nc.variableSetModes and nc.variableSetModes[1] then
			local mode = gid(nc.variableSetModes[1].id)
			for _, k in { styleKey(nc.variableSetID), gid(nc.guid), nc.key } do
				if k and mode then
					ctx.defaultModes[k] = mode
				end
			end
		elseif nc.type == "VARIABLE" and nc.variableDataValues and nc.variableDataValues.entries then
			local k = nc.key or gid(nc.guid)
			if k and not ctx.variables[k] then
				ctx.variables[k] = { set = styleKey(nc.variableSetID), entries = nc.variableDataValues.entries }
			end
		end
	end
	for id, n in nodes do
		if type(n.props.key) == "string" and n.props.key ~= "" then
			ctx.styles[n.props.key] = n.props
		end
		ctx.styles[id] = n.props
	end
	return ctx
end

function M.pages(ctx)
	local out = {}
	for i, p in ctx.pages do
		local count = 0
		for _, c in p.children or {} do
			if c.props.visible ~= false then
				count += 1
			end
		end
		table.insert(out, { index = i, id = gid(p.props.guid), name = p.props.name or ("Page " .. i), layers = count })
	end
	return out
end

-- ── variables and styles (the format's semantics) ──────────────────────────────
local Conv = {}
Conv.__index = Conv

function Conv:findMode(node, set)
	local n = node
	while n do
		local entries = n.props.variableModeBySetMap and n.props.variableModeBySetMap.entries
		if entries then
			for _, e in entries do
				if styleKey(e.variableSetID) == set and e.variableModeID then
					return gid(e.variableModeID)
				end
			end
		end
		n = n.parent
	end
	return self.ctx.defaultModes[set]
end

function Conv:resolveVar(node, data, depth)
	depth = (depth or 0) + 1
	if type(data) ~= "table" or type(data.value) ~= "table" or depth > 16 then
		return nil
	end
	if data.dataType == "ALIAS" then
		local key = styleKey(data.value.alias)
		local v = key and self.ctx.variables[key]
		if not v then
			return nil
		end
		if #v.entries <= 1 then
			return self:resolveVar(node, v.entries[1] and v.entries[1].variableData, depth)
		end
		local mode = v.set and self:findMode(node, v.set)
		if mode then
			for _, e in v.entries do
				if e.modeID and gid(e.modeID) == mode then
					return self:resolveVar(node, e.variableData, depth)
				end
			end
		end
		return self:resolveVar(node, v.entries[1] and v.entries[1].variableData, depth)
	end
	return data.value
end

function Conv:colorVar(node, data)
	if type(data) == "table" and data.resolvedDataType == "COLOR" then
		local v = self:resolveVar(node, data)
		return v and v.colorValue
	end
	return nil
end

function Conv:paintColors(paints, node)
	local out = {}
	for i, p in paints do
		local q = table.clone(p)
		if p.stops then
			q.stops = {}
			for k, s in p.stops do
				local var = s.colorVar or (p.stopsVar and p.stopsVar[k] and p.stopsVar[k].colorVar)
				local c = self:colorVar(node, var)
				q.stops[k] = if c then { color = c, position = s.position } else s
			end
		else
			local c = self:colorVar(node, p.colorVar)
			if c then
				q.color, q.opacity = c, 1
			end
		end
		out[i] = q
	end
	return out
end

function Conv:style(ref)
	local k = styleKey(ref)
	return k and self.ctx.styles[k]
end

function Conv:applyStyles(props, node)
	local f = self:style(props.styleIdForFill)
	if f and f.fillPaints ~= nil then
		props.fillPaints = self:paintColors(f.fillPaints, node)
		props.__fillStyle = f
	end
	local s = self:style(props.styleIdForStrokeFill)
	if s and s.fillPaints ~= nil then
		props.strokePaints = self:paintColors(s.fillPaints, node)
	end
	local e = self:style(props.styleIdForEffect)
	if e and e.effects ~= nil then
		props.effects = e.effects
	end
	local t = self:style(props.styleIdForText)
	if t then
		for _, k in { "fontName", "textCase", "fontSize", "textDecoration", "letterSpacing", "lineHeight", "paragraphSpacing" } do
			if t[k] ~= nil then
				props[k] = t[k]
			end
		end
	end
end

local FLOAT_FIELDS = {
	OPACITY = { "opacity" }, STROKE_WEIGHT = { "strokeWeight" }, STACK_SPACING = { "stackSpacing" },
	STACK_PADDING_LEFT = { "stackHorizontalPadding" }, STACK_PADDING_TOP = { "stackVerticalPadding" },
	STACK_PADDING_RIGHT = { "stackPaddingRight" }, STACK_PADDING_BOTTOM = { "stackPaddingBottom" },
	BORDER_TOP_WEIGHT = { "borderTopWeight" }, BORDER_BOTTOM_WEIGHT = { "borderBottomWeight" },
	BORDER_LEFT_WEIGHT = { "borderLeftWeight" }, BORDER_RIGHT_WEIGHT = { "borderRightWeight" },
	STACK_COUNTER_SPACING = { "stackCounterSpacing" }, FONT_SIZE = { "fontSize" },
	RECTANGLE_TOP_LEFT_CORNER_RADIUS = { "rectangleTopLeftCornerRadius" },
	RECTANGLE_TOP_RIGHT_CORNER_RADIUS = { "rectangleTopRightCornerRadius" },
	RECTANGLE_BOTTOM_LEFT_CORNER_RADIUS = { "rectangleBottomLeftCornerRadius" },
	RECTANGLE_BOTTOM_RIGHT_CORNER_RADIUS = { "rectangleBottomRightCornerRadius" },
	CORNER_RADIUS = { "cornerRadius", "rectangleTopLeftCornerRadius", "rectangleTopRightCornerRadius",
		"rectangleBottomLeftCornerRadius", "rectangleBottomRightCornerRadius" },
}

function Conv:propRef(node, data, depth)
	depth = (depth or 0) + 1
	local def = type(data) == "table" and type(data.value) == "table" and type(data.value.propRefValue) == "table"
		and data.value.propRefValue.defId
	if not def or depth > 16 then
		return data
	end
	local n = node
	while n do
		for _, a in n.props.componentPropAssignments or {} do
			if sameGuid(def, a.defID) then
				return self:propRef(n, a.varValue, depth)
			end
		end
		n = n.parent
	end
	return data
end

function Conv:resolveNodeVars(node, entries)
	for _, e in entries or {} do
		local field = e.variableField
		local v = self:resolveVar(node, self:propRef(node, e.variableData))
		if field == "TEXT_DATA" and v then
			if v.textDataValue then
				node.props.textData = v.textDataValue
			elseif v.textValue ~= nil then
				node.props.textData = { characters = v.textValue }
			end
		elseif field == "VISIBLE" and v and v.boolValue ~= nil then
			node.props.visible = v.boolValue
		elseif field == "OVERRIDDEN_SYMBOL_ID" and v and v.symbolIdValue and gid(v.symbolIdValue.guid) then
			node.props.overriddenSymbolID = v.symbolIdValue.guid
		elseif FLOAT_FIELDS[field] and v and v.floatValue ~= nil then
			for _, k in FLOAT_FIELDS[field] do
				node.props[k] = v.floatValue
			end
		elseif (field == "WIDTH" or field == "HEIGHT") and v and v.floatValue ~= nil then
			local s = node.props.size or { x = 0, y = 0 }
			node.props.size = if field == "WIDTH" then { x = v.floatValue, y = s.y } else { x = s.x, y = v.floatValue }
		end
	end
end

function Conv:clone(n)
	local c = { props = deep(n.props), children = nil, parent = nil }
	if n.children then
		c.children = {}
		for _, k in n.children do
			local kc = self:clone(k)
			kc.parent = c
			table.insert(c.children, kc)
		end
	end
	return c
end

local function splitOverrides(list, key)
	local here, deeper = {}, {}
	for _, o in list do
		local guids = o.guidPath and o.guidPath.guids
		if guids and #guids > 0 and sameGuid(guids[1], key) then
			if #guids > 1 then
				local rest = table.clone(o)
				rest.guidPath = { guids = table.move(guids, 2, #guids, 1, {}) }
				table.insert(deeper, rest)
			else
				table.insert(here, o)
			end
		end
	end
	return here, deeper
end

local KEEP_ON_SWAP = { "guid", "parentIndex", "overrideKey", "size", "transform", "visible", "parameterConsumptionMap",
	"componentPropAssignments", "symbolData", "derivedSymbolData", "variableModeBySetMap" }

function Conv:swapInstance(node, symbolGuid)
	local sym = self.ctx.nodes[gid(symbolGuid) or ""]
	if not sym then
		return false
	end
	local keep = {}
	for _, k in KEEP_ON_SWAP do
		keep[k] = node.props[k]
	end
	node.props = deep(sym.props)
	node.props.type = "INSTANCE"
	for k, v in keep do
		node.props[k] = v
	end
	return true
end

function Conv:applyOverrides(node, overrides, derived)
	local key = node.props.overrideKey or node.props.guid
	local here, deeper = splitOverrides(overrides, key)
	local dHere, dDeeper = splitOverrides(derived, key)
	local name
	if node.props.type == "INSTANCE" then
		for _, o in here do
			if gid(o.overriddenSymbolID) then
				name = node.props.name
				self:swapInstance(node, o.overriddenSymbolID)
				break
			end
		end
	end
	for _, o in here do
		self:applyStyles(o, node)
		local before = node.props
		local assigns, fills, strokes = before.componentPropAssignments, before.fillPaints, before.strokePaints
		local fillStyle, strokeStyle, modes = before.styleIdForFill, before.styleIdForStrokeFill, before.variableModeBySetMap
		for k, v in o do
			if k ~= "guidPath" then
				node.props[k] = deep(v)
			end
		end
		if modes and not node.props.variableModeBySetMap then
			node.props.variableModeBySetMap = modes
		end
		if o.componentPropAssignments and assigns then
			for _, a in assigns do
				local found = false
				for _, b in o.componentPropAssignments do
					if sameGuid(a.defID, b.defID) then
						found = true
					end
				end
				if not found then
					table.insert(node.props.componentPropAssignments, a)
				end
			end
		end
		node.props.guidPath = nil
		-- keep variable bindings the override didn't restate
		for _, pair in { { node.props.fillPaints, fills }, { node.props.strokePaints, strokes } } do
			local now, was = pair[1], pair[2]
			if now and was then
				for i, p in now do
					if not p.colorVar and was[i] and was[i].colorVar then
						p.colorVar = was[i].colorVar
					end
				end
			end
		end
		if o.fillPaints then
			local st = self:style(fillStyle)
			if st and st.fillPaints then
				node.props.fillPaints = self:paintColors(st.fillPaints, node)
			end
		end
		if o.strokePaints then
			local st = self:style(strokeStyle)
			if st and st.fillPaints then
				node.props.strokePaints = self:paintColors(st.fillPaints, node)
			end
		end
		if node.props.fillPaints then
			node.props.fillPaints = self:paintColors(node.props.fillPaints, node)
		end
		if node.props.strokePaints then
			node.props.strokePaints = self:paintColors(node.props.strokePaints, node)
		end
		if gid(o.overriddenSymbolID) then
			node.props.symbolData = node.props.symbolData or {}
			node.props.symbolData.symbolID = o.overriddenSymbolID
		end
		local vc = o.variableConsumptionMap or o.parameterConsumptionMap
		self:resolveNodeVars(node, vc and vc.entries)
	end
	if name then
		node.props.name = name
	end
	for _, o in dHere do
		for k, v in o do
			if k ~= "guidPath" and v ~= nil then
				node.props[k] = deep(v)
			end
		end
		node.props.styleIdForFill, node.props.styleIdForStrokeFill = nil, nil
		node.props.styleIdForEffect, node.props.styleIdForText = nil, nil
	end
	if node.props.type == "INSTANCE" then
		node.props.symbolData = node.props.symbolData or {}
		node.props.symbolData.symbolOverrides = node.props.symbolData.symbolOverrides or {}
		for _, o in deeper do
			table.insert(node.props.symbolData.symbolOverrides, o)
		end
		node.props.derivedSymbolData = node.props.derivedSymbolData or {}
		for _, o in dDeeper do
			table.insert(node.props.derivedSymbolData, o)
		end
	elseif node.children then
		local o2 = table.clone(overrides)
		for _, o in deeper do
			table.insert(o2, o)
		end
		local d2 = table.clone(derived)
		for _, o in dDeeper do
			table.insert(d2, o)
		end
		for _, c in node.children do
			self:applyOverrides(c, o2, d2)
		end
	end
end

-- ── geometry ────────────────────────────────────────────────────────────
local function le32(s, p)
	local a, b, c, d = string.byte(s, p, p + 3)
	if not d then
		return nil
	end
	return a + b * 256 + c * 65536 + d * 16777216
end
local function f32(s, p)
	local u = le32(s, p)
	if not u then
		return nil
	end
	local sign = if u >= 0x80000000 then -1 else 1
	local e = (u // 8388608) % 256
	local m = u % 8388608
	if e == 0 then
		return sign * m * 2 ^ -149
	elseif e == 255 then
		return 0
	end
	return sign * (1 + m / 8388608) * 2 ^ (e - 127)
end

function M.vectorNetwork(bytes: string)
	if type(bytes) ~= "string" or #bytes < 12 then
		return nil
	end
	local nv, ns, nr = le32(bytes, 1), le32(bytes, 5), le32(bytes, 9)
	local p = 13
	local verts, segs, regions = {}, {}, {}
	for i = 1, nv do
		if p + 11 > #bytes then
			return nil
		end
		verts[i - 1] = { style = le32(bytes, p), x = f32(bytes, p + 4), y = f32(bytes, p + 8) }
		p += 12
	end
	for i = 1, ns do
		if p + 27 > #bytes then
			return nil
		end
		local sv, ev = le32(bytes, p + 4), le32(bytes, p + 16)
		if sv >= nv or ev >= nv then
			return nil
		end
		segs[i - 1] = {
			start = { vertex = sv, dx = f32(bytes, p + 8), dy = f32(bytes, p + 12) },
			["end"] = { vertex = ev, dx = f32(bytes, p + 20), dy = f32(bytes, p + 24) },
		}
		p += 28
	end
	for _ = 1, nr do
		if p + 7 > #bytes then
			return nil
		end
		local w = le32(bytes, p)
		local nl = le32(bytes, p + 4)
		p += 8
		local loops = {}
		for _ = 1, nl do
			if p + 3 > #bytes then
				return nil
			end
			local n = le32(bytes, p)
			p += 4
			if p + n * 4 - 1 > #bytes then
				return nil
			end
			local list = {}
			for k = 1, n do
				local s = le32(bytes, p)
				if s >= ns then
					return nil
				end
				list[k] = s
				p += 4
			end
			table.insert(loops, list)
		end
		table.insert(regions, { winding = if w % 2 == 1 then "NONZERO" else "ODD", loops = loops })
	end
	return { vertices = verts, segments = segs, regions = regions }
end

local function flip(seg)
	return { start = seg["end"], ["end"] = seg.start }
end

-- Orients a loop's segments end to start (the reference editor's Vpt).
local function orient(list)
	if #list < 2 then
		return list
	end
	local t = {}
	for i, s in list do
		t[i] = { start = table.clone(s.start), ["end"] = table.clone(s["end"]) }
	end
	if t[1]["end"].vertex ~= t[2].start.vertex and t[1]["end"].vertex ~= t[2]["end"].vertex then
		t[1] = flip(t[1])
	end
	for i = 2, #t do
		if t[i - 1]["end"].vertex ~= t[i].start.vertex then
			t[i] = flip(t[i])
		end
	end
	return t
end

local function straight(s)
	return s.start.dx == 0 and s.start.dy == 0 and s["end"].dx == 0 and s["end"].dy == 0
end

-- A rounded corner where straight `inS` meets straight `outS` (Figma's vertex
-- corner radius): the points it cuts back to and the cubic between them.
local function cornerAt(verts, inS, outS, radius)
	if not (radius and radius > 0 and straight(inS) and straight(outS)) then
		return nil
	end
	local V, A, B = verts[inS["end"].vertex], verts[inS.start.vertex], verts[outS["end"].vertex]
	local ax, ay, bx, by = A.x - V.x, A.y - V.y, B.x - V.x, B.y - V.y
	local la, lb = math.sqrt(ax * ax + ay * ay), math.sqrt(bx * bx + by * by)
	if la < 1e-6 or lb < 1e-6 then
		return nil
	end
	ax, ay, bx, by = ax / la, ay / la, bx / lb, by / lb
	local th = math.acos(math.clamp(ax * bx + ay * by, -1, 1))
	if th < 1e-3 or th > math.pi - 1e-3 then
		return nil
	end
	local t = math.min(radius / math.tan(th / 2), la / 2, lb / 2)
	local r = t * math.tan(th / 2)
	local h = 4 / 3 * math.tan((math.pi - th) / 4) * r
	return {
		x1 = V.x + ax * t, y1 = V.y + ay * t, x2 = V.x + bx * t, y2 = V.y + by * t,
		c1x = V.x + ax * (t - h), c1y = V.y + ay * (t - h), c2x = V.x + bx * (t - h), c2y = V.y + by * (t - h),
	}
end

-- One run of joined segments: closed when it ends where it began.
local function emitRun(verts, run, radiusOf, out)
	local n = #run
	local closed = n > 1 and run[n]["end"].vertex == run[1].start.vertex
	local joins = {} -- joins[k]: the corner after run[k]
	for k = 1, n do
		local nxt = if k < n then run[k + 1] elseif closed then run[1] else nil
		if nxt and radiusOf then
			joins[k] = cornerAt(verts, run[k], nxt, radiusOf(run[k]["end"].vertex))
		end
	end
	local function startOf(k)
		local prev = if k > 1 then joins[k - 1] elseif closed then joins[n] else nil
		if prev then
			return prev.x2, prev.y2
		end
		local v = verts[run[k].start.vertex]
		return v.x, v.y
	end
	local sx, sy = startOf(1)
	table.insert(out, "M" .. num(sx) .. " " .. num(sy))
	for k, sg in run do
		local va, vb = verts[sg.start.vertex], verts[sg["end"].vertex]
		local j = joins[k]
		local ex, ey = if j then j.x1 else vb.x, if j then j.y1 else vb.y
		if straight(sg) then
			table.insert(out, "L" .. num(ex) .. " " .. num(ey))
		else
			table.insert(out, "C" .. num(va.x + sg.start.dx) .. " " .. num(va.y + sg.start.dy) .. " "
				.. num(vb.x + sg["end"].dx) .. " " .. num(vb.y + sg["end"].dy) .. " " .. num(ex) .. " " .. num(ey))
		end
		if j then
			table.insert(out, "C" .. num(j.c1x) .. " " .. num(j.c1y) .. " " .. num(j.c2x) .. " " .. num(j.c2y) .. " "
				.. num(j.x2) .. " " .. num(j.y2))
		end
	end
	if closed then
		table.insert(out, "Z")
	end
end

local function pathOf(verts, segs, out, radiusOf)
	local run = {}
	for _, s in segs do
		local last = run[#run]
		local closedRun = #run > 1 and last["end"].vertex == run[1].start.vertex
		if last and (last["end"].vertex ~= s.start.vertex or closedRun) then
			emitRun(verts, run, radiusOf, out)
			run = {}
		end
		table.insert(run, s)
	end
	if #run > 0 then
		emitRun(verts, run, radiusOf, out)
	end
end

-- opts.radius(vertex index) → corner radius; opts.sx/sy scale the network
-- (normalizedSize space) into the layer's own size, where Figma's radii are.
function M.networkPath(net, opts)
	opts = opts or {}
	local sx, sy = opts.sx or 1, opts.sy or 1
	local verts, segs = net.vertices, net.segments
	if sx ~= 1 or sy ~= 1 then
		verts, segs = {}, {}
		for i, v in net.vertices do
			verts[i] = { style = v.style, x = v.x * sx, y = v.y * sy }
		end
		for i, sg in net.segments do
			segs[i] = {
				start = { vertex = sg.start.vertex, dx = sg.start.dx * sx, dy = sg.start.dy * sy },
				["end"] = { vertex = sg["end"].vertex, dx = sg["end"].dx * sx, dy = sg["end"].dy * sy },
			}
		end
	end
	local radiusOf = opts.radius and function(i)
		return opts.radius(verts[i] and verts[i].style or 0)
	end
	local out = {}
	local winding
	if #net.regions > 0 then
		for _, r in net.regions do
			for _, loop in r.loops do
				local list = {}
				for _, i in loop do
					table.insert(list, segs[i])
				end
				if #list > 0 then
					pathOf(verts, orient(list), out, radiusOf)
				end
			end
			winding = r.winding
		end
	else
		local list = {}
		for i = 0, #segs + (if segs[0] then 0 else -1) do
			if segs[i] then
				table.insert(list, segs[i])
			end
		end
		pathOf(verts, orient(list), out, radiusOf)
	end
	return table.concat(out), winding
end

function M.commandsPath(bytes: string): string?
	if type(bytes) ~= "string" then
		return nil
	end
	local out = {}
	local p, n = 1, #bytes
	while p <= n do
		local op = string.byte(bytes, p)
		p += 1
		local count = ({ [0] = 0, 2, 2, 4, 6 })[op]
		if count == nil or p + count * 4 - 1 > n then
			return nil
		end
		local parts = { ({ [0] = "Z", "M", "L", "Q", "C" })[op] }
		for k = 0, count - 1 do
			table.insert(parts, num(f32(bytes, p + k * 4)))
		end
		p += count * 4
		table.insert(out, parts[1] .. table.concat(parts, " ", 2))
	end
	return table.concat(out)
end

-- ── paints and effects ──────────────────────────────────────────────────
local MODE = { FILL = "cover", FIT = "contain", STRETCH = "stretch", TILE = "cover" }

function Conv:imageUrl(paint)
	local hash = paint.image and paint.image.hash
	if type(hash) ~= "string" or hash == "" then
		self:note("image-missing", "An image fill has no picture data")
		return nil
	end
	local hex = string.gsub(hash, ".", function(c)
		return fmt("%02x", string.byte(c))
	end)
	local url = self.images[hex]
	if not url then
		url = "images/" .. hex .. ".png"
		self.missing[hex] = true
	end
	self.used[hex] = url
	return url
end

function Conv:fills(paints, size)
	if type(paints) ~= "table" then
		return nil
	end
	local out = {}
	for _, p in paints do
		local enabled = p.visible == true or p.visible == nil
		local blend = BLEND[p.blendMode]
		local t = p.type
		if t == "SOLID" then
			local c = colorHex(p.color, p.opacity or 1)
			if c then
				if enabled and not blend then
					table.insert(out, c)
				else
					table.insert(out, { type = "color", color = c, enabled = if enabled then nil else false, blendMode = blend })
				end
			end
		elseif t == "IMAGE" then
			local f = { type = "image", url = self:imageUrl(p), mode = MODE[p.imageScaleMode] or "cover",
				enabled = if enabled then nil else false, blendMode = blend }
			if p.opacity and p.opacity < 1 then
				f.opacity = round(p.opacity, 4)
			end
			if p.imageScaleMode == "TILE" then
				self:note("image-tile", "Tiled image fills cover their layer")
			end
			if p.imageScaleMode == "STRETCH" and p.transform and size then
				local inv = invert(mat(p.transform))
				if inv then
					f.transform = { round(inv[1], 6), round(inv[2], 6), round(inv[3], 6), round(inv[4], 6), round(inv[5], 6), round(inv[6], 6) }
				end
			end
			local rot = p.rotation or 0
			local w, h = p.originalImageWidth, p.originalImageHeight
			if rot ~= 0 and size and w and h and w > 0 and h > 0 and (f.mode == "cover" or f.mode == "contain") then
				local ew, eh = w, h
				if math.floor(rot / 90 + 0.5) % 2 ~= 0 then
					ew, eh = h, w
				end
				local sx, sy = size.x / ew, size.y / eh
				local s = if f.mode == "cover" then math.max(sx, sy) else math.min(sx, sy)
				-- image pixels → centred, rotated, scaled, moved to the box centre, normalised
				local r = -math.rad(rot)
				local m = { w, 0, 0, h, -w / 2, -h / 2 }
				m = mul({ cos(r), sin(r), -sin(r), cos(r), 0, 0 }, m)
				m = mul({ s, 0, 0, s, size.x / 2, size.y / 2 }, m)
				m = mul({ 1 / size.x, 0, 0, 1 / size.y, 0, 0 }, m)
				f.mode = "stretch"
				f.transform = { round(m[1], 6), round(m[2], 6), round(m[3], 6), round(m[4], 6), round(m[5], 6), round(m[6], 6) }
			end
			table.insert(out, f)
		elseif t == "GRADIENT_LINEAR" or t == "GRADIENT_RADIAL" or t == "GRADIENT_ANGULAR" then
			local inv = p.transform and invert(mat(p.transform))
			if inv and p.stops then
				local stops = {}
				for _, s in p.stops do
					table.insert(stops, { color = colorHex(s.color, 1) or "#000000ff", position = round(s.position or 0, 4) })
				end
				local g = { type = "gradient", enabled = if enabled then nil else false, blendMode = blend }
				if (p.opacity or 1) < 1 then
					g.opacity = round(p.opacity, 4)
				end
				if t == "GRADIENT_LINEAR" then
					local ex, ey = apply(inv, 0, 0.5)
					local rx, ry = apply(inv, 1, 0.5)
					local ix, iy = apply(inv, 0, 1)
					local lx, ly = ix - ex, iy - ey
					local d = sqrt(lx * lx + ly * ly)
					if d ~= 0 then
						lx, ly = lx / d, ly / d
					end
					local fx, fy = -ly, lx
					local m = fx * (ry - ey) - fy * (rx - ex)
					local hrad = atan2(fy, fx) + pi / 2
					if m < 0 then
						m, hrad = -m, hrad + pi
					end
					g.gradientType = "linear"
					g.center = { x = round((ex + rx) / 2), y = round((ey + ry) / 2) }
					g.rotation = round(-math.deg(hrad), 3)
					g.size = { height = round(m) }
				elseif t == "GRADIENT_RADIAL" then
					local cx, cy = apply(inv, 0.5, 0.5)
					local rx, ry = apply(inv, 1, 0.5)
					local ix, iy = apply(inv, 0.5, 1)
					local l0, l1, l2, l3 = rx - cx, ix - cx, ry - cy, iy - cy
					local u = l0 * l0 + l1 * l1
					local dd = l0 * l2 + l1 * l3
					local f = l2 * l2 + l3 * l3
					local pp = u + f
					local mm = u * f - dd * dd
					local hh = sqrt(math.max(0, pp * pp - 4 * mm))
					local g1, g2 = (pp + hh) / 2, (pp - hh) / 2
					g.gradientType = "radial"
					g.center = { x = round(cx), y = round(cy) }
					g.size = { width = round(sqrt(math.max(0, g2)) * 2), height = round(sqrt(math.max(0, g1)) * 2) }
					g.rotation = round(-math.deg(atan2(g1 - u, dd) + pi / 2), 3)
				else
					local cx, cy = apply(inv, 0.5, 0.5)
					local rx, ry = apply(inv, 1, 0.5)
					local ix, iy = apply(inv, 0.5, 1)
					local a = atan2(ry - cy, rx - cx) + pi / 2
					local cross = (ix - cx) * (ry - cy) - (iy - cy) * (rx - cx)
					local dir = if cross > 0 then -1 else 1
					local d1 = sqrt((rx - cx) ^ 2 + (ry - cy) ^ 2) * 2
					local d2 = dir * sqrt((ix - cx) ^ 2 + (iy - cy) ^ 2) * 2
					table.sort(stops, function(x, y)
						return x.position < y.position
					end)
					if #stops >= 2 and (stops[1].position ~= 0 or stops[#stops].position ~= 1) then
						-- wrap: the colour at 0/1 between the last and the first stop
						local s0, s1 = stops[1], stops[#stops]
						local span = s0.position + (1 - s1.position)
						local tt = if span > 0 then s0.position / span else 0
						local function ch(c, i)
							return tonumber(c:sub(i, i + 1), 16) or 255
						end
						local mix = "#"
						for i = 2, 8, 2 do
							local va, vb = ch(s0.color, i), ch(s1.color, i)
							mix ..= fmt("%02x", math.floor(va + (vb - va) * tt + 0.5))
						end
						if s0.position ~= 0 then
							table.insert(stops, 1, { color = mix, position = 0 })
						end
						if s1.position ~= 1 then
							table.insert(stops, { color = mix, position = 1 })
						end
					end
					g.gradientType = "angular"
					g.center = { x = round(cx), y = round(cy) }
					g.size = { width = round(d2), height = round(d1) }
					g.rotation = round(-math.deg(a), 3)
				end
				g.colors = stops
				if g.center.x == 0.5 and g.center.y == 0.5 then
					g.center = nil
				end
				table.insert(out, g)
			end
		elseif t ~= nil then
			self:note("fill-" .. tostring(t), tostring(t):lower():gsub("_", " ") .. " fills are left out")
		end
	end
	if #out == 0 then
		return nil
	end
	return if #out == 1 then out[1] else out
end

function Conv:effects(list)
	if type(list) ~= "table" then
		return nil
	end
	local out = {}
	for _, e in list do
		local enabled = if e.visible == false then false else nil
		local r = (e.radius or 0) * 0.875
		if e.type == "FOREGROUND_BLUR" then
			table.insert(out, { type = "blur", radius = round(r, 3), enabled = enabled })
		elseif e.type == "BACKGROUND_BLUR" then
			table.insert(out, { type = "background_blur", radius = round(r, 3), enabled = enabled })
		elseif e.type == "DROP_SHADOW" or e.type == "INNER_SHADOW" then
			local c = e.color or {}
			local s = { type = "shadow", shadowType = if e.type == "DROP_SHADOW" then "outer" else "inner",
				enabled = enabled, color = colorHex({ r = c.r, g = c.g, b = c.b, a = c.a or 0 }),
				blendMode = BLEND[e.blendMode] }
			local o = e.offset or {}
			if (o.x or 0) ~= 0 or (o.y or 0) ~= 0 then
				s.offset = { x = round(o.x or 0, 3), y = round(o.y or 0, 3) }
			end
			if r ~= 0 then
				s.blur = round(r, 3)
			end
			if (e.spread or 0) ~= 0 then
				s.spread = round(e.spread, 3)
				self:note("shadow-spread", "Shadow spread may draw differently")
			end
			table.insert(out, s)
		elseif e.type ~= nil then
			self:note("effect-" .. tostring(e.type), tostring(e.type):lower():gsub("_", " ") .. " effects are left out")
		end
	end
	if #out == 0 then
		return nil
	end
	return if #out == 1 then out[1] else out
end

local ALIGN = { CENTER = "center", INSIDE = "inner", OUTSIDE = "outer" }
local JOIN = { MITER = "miter", BEVEL = "bevel", ROUND = "round" }
local CAP = { NONE = "butt", ROUND = "round", SQUARE = "square" }

function Conv:strokes(out, p)
	local fills = self:fills(p.strokePaints, p.size)
	if not fills then
		return
	end
	out.stroke = fills
	if p.borderStrokeWeightsIndependent then
		out.strokeWidth = { top = p.borderTopWeight or 0, right = p.borderRightWeight or 0,
			bottom = p.borderBottomWeight or 0, left = p.borderLeftWeight or 0 }
	elseif p.strokeWeight then
		out.strokeWidth = round(p.strokeWeight, 3)
	end
	out.strokeAlignment = ALIGN[p.strokeAlign]
	out.strokeLinejoin = JOIN[p.strokeJoin]
	out.strokeLinecap = CAP[p.strokeCap]
	if p.strokeCap and not CAP[p.strokeCap] then
		self:note("stroke-cap", "Arrow and marker stroke ends are drawn plain")
	end
	local dash = p.dashPattern
	if type(dash) == "table" and #dash > 0 then
		local d = {}
		for i, v in dash do
			d[i] = v
		end
		if #d % 2 == 1 then
			table.move(d, 1, #d, #d + 1, d)
		end
		for i = 2, #d, 2 do
			if d[i] == 0 then
				d[i] = d[i - 1]
			end
		end
		out.strokeDash = d
	end
end

local function corners(out, p)
	local tl, tr = p.rectangleTopLeftCornerRadius or 0, p.rectangleTopRightCornerRadius or 0
	local br, bl = p.rectangleBottomRightCornerRadius or 0, p.rectangleBottomLeftCornerRadius or 0
	if tl ~= 0 or tr ~= 0 or br ~= 0 or bl ~= 0 then
		if tl == tr and tr == br and br == bl then
			out.cornerRadius = round(tl, 3)
		else
			out.cornerRadius = { round(tl, 3), round(tr, 3), round(br, 3), round(bl, 3) }
		end
	elseif p.cornerRadius and p.cornerRadius ~= 0 then
		out.cornerRadius = round(p.cornerRadius, 3)
	end
end

-- ── layout ──────────────────────────────────────────────────────────────
local JUSTIFY = { MIN = "start", CENTER = "center", MAX = "end", SPACE_EVENLY = "space_between", SPACE_BETWEEN = "space_between" }
local ITEMS = { MIN = "start", CENTER = "center", MAX = "end", BASELINE = "start" }

local function sizing(node, axis) -- "fixed" | "fill" | "fit"
	local other = if axis == "h" then "VERTICAL" else "HORIZONTAL"
	local mine = if axis == "h" then "HORIZONTAL" else "VERTICAL"
	local p = node.props
	local parentMode = node.parent and node.parent.props.stackMode
	local inParent = if parentMode == "VERTICAL" then "VERTICAL" elseif parentMode == "HORIZONTAL" then "HORIZONTAL" else nil
	local own = if p.stackMode == "VERTICAL" then "VERTICAL" elseif p.stackMode == "HORIZONTAL" then "HORIZONTAL" else nil
	local absolute = p.stackPositioning == "ABSOLUTE"
	if not absolute and inParent == other and p.stackChildAlignSelf == "STRETCH" then
		return "fill"
	end
	if not absolute and inParent == mine and (p.stackChildPrimaryGrow or 0) > 0 then
		return "fill"
	end
	if own == other and p.stackCounterSizing == "RESIZE_TO_FIT_WITH_IMPLICIT_SIZE" then
		return "fit"
	end
	if own == mine and p.stackPrimarySizing ~= nil and p.stackPrimarySizing ~= "FIXED" then
		return "fit"
	end
	return "fixed"
end

local function sized(kind, v)
	if kind == "fill" then
		return "fill_container(" .. num(v) .. ")"
	elseif kind == "fit" then
		return "fit_content(" .. num(v) .. ")"
	end
	return round(v, 3)
end

local function layout(out, p)
	local mode = p.stackMode
	if p.stackWrap == "WRAP" and (mode == "HORIZONTAL" or mode == "VERTICAL") then
		-- Design Lab's auto layout doesn't wrap: children stay where Figma put them
		out.layout = "none"
		return "wrap"
	end
	if mode == "HORIZONTAL" or mode == "VERTICAL" then
		out.layout = if mode == "HORIZONTAL" then "horizontal" else "vertical"
		if (p.stackSpacing or 0) ~= 0 then
			out.gap = round(p.stackSpacing, 3)
		end
		local top = p.stackVerticalPadding or 0
		local left = p.stackHorizontalPadding or 0
		local right = p.stackPaddingRight or left
		local bottom = p.stackPaddingBottom or top
		if top ~= 0 or left ~= 0 or right ~= 0 or bottom ~= 0 then
			if top == bottom and left == right then
				out.padding = if top == left then round(top, 3) else { round(top, 3), round(left, 3) }
			else
				out.padding = { round(top, 3), round(right, 3), round(bottom, 3), round(left, 3) }
			end
		end
		local j = JUSTIFY[p.stackPrimaryAlignItems]
		if j and j ~= "start" then
			out.justifyContent = j
		end
		local a = ITEMS[p.stackCounterAlignItems]
		if a and a ~= "start" then
			out.alignItems = a
		end
		return true
	end
	if mode == "GRID" then
		return "grid"
	end
	out.layout = "none"
	return false
end

-- ── nodes ───────────────────────────────────────────────────────────────
local WEIGHTS = {
	{ "Thin", "100" }, { "ExtraLight", "200" }, { "Extra Light", "200" }, { "UltraLight", "200" }, { "Light", "300" },
	{ "Regular", "normal" }, { "SemiBold", "600" }, { "Semi Bold", "600" }, { "DemiBold", "600" },
	{ "ExtraBold", "800" }, { "Extra Bold", "800" }, { "UltraBold", "800" }, { "ExtraBlack", "950" },
	{ "Extra Black", "950" }, { "Black", "900" }, { "Heavy", "900" }, { "Bold", "700" }, { "Medium", "500" },
	{ "Book", "normal" }, { "Normal", "normal" },
}

function Conv:note(code, message, id)
	local r = self.report
	local row = r.byCode[code]
	if not row then
		row = { code = code, message = message, count = 0, ids = {} }
		r.byCode[code] = row
		table.insert(r.notes, row)
	end
	row.count += 1
	if id and #row.ids < 20 then
		table.insert(row.ids, id)
	end
end

-- A component's lasting identity, the only thing that links to one from an
-- earlier import: Figma's component key, else the source file's key with its
-- layer id (a file's originFileKey; a clipboard's figmeta and pasteFileKey).
function Conv:identity(id)
	local s = id and self.ctx.nodes[id]
	local k = s and s.props.componentKey
	if type(k) == "string" and k ~= "" then
		return "key:" .. k
	end
	local f, g = self.ctx.originKey, nil
	if self.clipboard then
		f, g = self.fileKey, self.ctx.pasteKey
	end
	if f and g and f ~= g then
		return nil -- two files named: no identity
	end
	f = f or g
	return if id and type(f) == "string" and f ~= "" then "file:" .. f .. ":" .. id else nil
end

function Conv:newId(base)
	local id = base
	local k = 1
	while self.ids[id] do
		k += 1
		id = base .. "_" .. k
	end
	self.ids[id] = true
	return id
end

local function figId(g, prefix)
	local s = gid(g)
	if not s then
		return (prefix or "") .. "fig"
	end
	local a, b = s:match("^(%d+):(%d+)$")
	return (prefix or "") .. "f" .. a .. "_" .. b
end

local function caseOf(chars, case)
	if case == "UPPER" then
		return string.upper(chars)
	elseif case == "LOWER" then
		return string.lower(chars)
	end
	return chars
end

-- Font, size, spacing, line height and decoration from q (a layer, or a
-- text run's style over it) onto out; `p` is the layer, for sizes in %.
function Conv:textStyle(out, q, p)
	local fn = q.fontName
	out.fontStyle, out.fontWeight = nil, nil
	if fn and fn.family then
		out.fontFamily = fn.family
		local style = fn.style or ""
		if style:find("Italic", 1, true) or style:find("Oblique", 1, true) then
			out.fontStyle = "italic"
		end
		for _, w in WEIGHTS do
			if style:find(w[1], 1, true) then
				out.fontWeight = w[2]
				break
			end
		end
		if out.fontWeight == "normal" then
			out.fontWeight = nil
		end
		self.fonts[fn.family] = true
	end
	local size = q.fontSize or p.fontSize
	if size then
		out.fontSize = round(size, 3)
	end
	local ls = q.letterSpacing
	out.letterSpacing = nil
	if ls and ls.value and ls.value ~= 0 then
		out.letterSpacing = round(if ls.units == "PERCENT" then ls.value / 100 * (size or 1) else ls.value, 3)
	end
	local lh = q.lineHeight
	out.lineHeight = nil
	if lh and lh.value then
		if lh.units == "RAW" then
			out.lineHeight = round(lh.value, 4)
		elseif lh.units == "PIXELS" then
			out.lineHeight = round(lh.value / (size or 1), 4)
		elseif lh.units == "PERCENT" and lh.value ~= 100 then
			out.lineHeight = round(lh.value / 100, 4)
		end
	end
	-- variable axes as lane 09 keeps them: wght is the weight, ital the style
	local fv = {}
	for _, v in q.fontVariations or {} do
		local tag = if type(v.axisTag) == "number" and v.axisTag > 0 then string.pack(">I4", v.axisTag) else nil
		if tag == "wght" and v.value then
			out.fontWeight = if abs(v.value - 400) < 0.5 then nil else tostring(math.floor(v.value + 0.5))
		elseif tag == "ital" and v.value then
			out.fontStyle = if v.value >= 0.5 then "italic" else nil
		elseif tag and v.value then
			fv[tag] = round(v.value, 2)
		end
	end
	out.fontVariations = if next(fv) then fv else nil
	out.underline, out.strikethrough = nil, nil
	if q.textDecoration == "UNDERLINE" then
		out.underline = true
	elseif q.textDecoration == "STRIKETHROUGH" then
		out.strikethrough = true
	end
end

local RUN_KEYS = { "fontName", "fontSize", "letterSpacing", "lineHeight", "textDecoration", "textCase", "fillPaints", "fontVariations" }

-- Figma's text runs: textData.characterStyleIDs (one per UTF-16 unit, the
-- tail left out means 0) into styleOverrideTable. Returns nil when the text
-- has one look, else what replaces the layer:
--   one line growing with its text: a row of texts, one per style;
--   several lines: a column of lines, each one text, or a row of texts when
--     it mixes styles and grows with its text;
--   a mixed line wrapping in a fixed width: its most used style, the runs
--     kept in metadata.figmaRuns (Design Lab text has one style).
function Conv:textRuns(out, p, source)
	local td = p.textData
	local ids, table_ = td and td.characterStyleIDs, td and td.styleOverrideTable
	local chars = td and td.characters
	if type(ids) ~= "table" or #ids == 0 or type(table_) ~= "table" or #table_ == 0 or type(chars) ~= "string" then
		return nil
	end
	local styles = {}
	for _, o in table_ do
		if o.styleID then
			styles[o.styleID] = o
		end
	end
	-- lines of runs over code points: { style, text, n (code points) }
	local lines = { { runs = {}, eol = 0 } }
	local styled = {}
	local unit = 0
	local ok = pcall(function()
		for _, cp in utf8.codes(chars) do
			local sid = ids[unit + 1] or 0
			if styles[sid] == nil then
				sid = 0
			end
			unit += if cp >= 0x10000 then 2 else 1
			styled[sid] = true
			local line = lines[#lines]
			if cp == 10 then
				line.eol = sid
				table.insert(lines, { runs = {}, eol = sid })
			else
				local last = line.runs[#line.runs]
				if last and last.style == sid then
					last.text ..= utf8.char(cp)
					last.n += 1
				else
					table.insert(line.runs, { style = sid, text = utf8.char(cp), n = 1 })
				end
			end
		end
	end)
	local kinds = 0
	for _ in styled do
		kinds += 1
	end
	if not ok or kinds < 2 then
		return nil
	end
	-- each run's look over the layer's
	local function look(sid)
		local q = {}
		for _, k in RUN_KEYS do
			q[k] = p[k]
		end
		local o = styles[sid]
		if o then
			for _, k in RUN_KEYS do
				if o[k] ~= nil then
					q[k] = o[k]
				end
			end
		end
		local t = {}
		self:textStyle(t, q, p)
		t.fill = if o and o.fillPaints then self:fills(o.fillPaints, p.size) else out.fill
		return t, q
	end
	local autoW = p.textAutoResize == "WIDTH_AND_HEIGHT"
	local serial = 0
	local function text(sid, content, wrap)
		local t, q = look(sid)
		serial += 1
		t.type = "text"
		t.id = self:newId(out.id .. "_r" .. serial)
		t.name = if content ~= "" then content else (out.name or "Text")
		t.content = caseOf(content, q.textCase or p.textCase)
		t.effect = out.effect
		t.stroke, t.strokeThickness = out.stroke, out.strokeThickness
		t.textAlign = out.textAlign
		if wrap then
			t.textGrowth, t.width = "fixed-width", "fill_container"
		end
		return t
	end
	local function most(runs)
		local count, best = {}, nil
		for _, r in runs do
			count[r.style] = (count[r.style] or 0) + r.n
			if best == nil or count[r.style] > count[best] then
				best = r.style
			end
		end
		return best
	end
	local function row(runs)
		local r = { type = "frame", layout = "horizontal", alignItems = "end", width = "fit_content",
			height = "fit_content", children = {} }
		for _, run in runs do
			table.insert(r.children, text(run.style, run.text, false))
		end
		return r
	end
	local function keepRuns(node, runs)
		local kept, from = {}, 1
		for _, r in runs do
			local _, q = look(r.style)
			table.insert(kept, { from = from, to = from + #r.text - 1, font = q.fontName and q.fontName.style, size = q.fontSize })
			from += #r.text
		end
		node.metadata = node.metadata or { type = "figma" }
		node.metadata.figmaRuns = kept
	end
	local function frame(kind)
		return { id = out.id, type = "frame", name = out.name, x = out.x, y = out.y, rotation = out.rotation,
			opacity = out.opacity, enabled = out.enabled, metadata = out.metadata, layoutPosition = out.layoutPosition,
			flipX = out.flipX, flipY = out.flipY, layout = kind, children = {} }
	end

	if #lines == 1 then
		local runs = lines[1].runs
		if autoW then
			local r = row(runs)
			local f = frame("horizontal")
			f.alignItems, f.width, f.height, f.children = "end", "fit_content", "fit_content", r.children
			self:note("rich-text-row", "Mixed text on one line becomes a row of texts, one per style", source)
			return f
		end
		-- one wrapping paragraph: the most used look
		local t = look(most(runs))
		for k, v in t do
			out[k] = v
		end
		keepRuns(out, runs)
		self:note("rich-text", "Mixed styles inside a wrapping line use its most used style; the runs stay in the layer's data", source)
		return nil
	end

	-- several lines: a column
	local col = frame("vertical")
	local gap = p.paragraphSpacing
	if type(gap) == "number" and gap > 0 then
		col.gap = round(gap, 3)
	end
	if autoW then
		col.width, col.height = "fit_content", "fit_content"
		col.alignItems = ({ center = "center", right = "end" })[out.textAlign or ""]
	else
		col.width = out.width
		col.height = if p.textAutoResize == "HEIGHT" then "fit_content" else out.height
		col.justifyContent = ({ middle = "center", bottom = "end" })[out.textAlignVertical or ""]
	end
	local flattened = false
	for _, line in lines do
		local runs = line.runs
		local kindsHere = {}
		for _, r in runs do
			kindsHere[r.style] = true
		end
		local n = 0
		for _ in kindsHere do
			n += 1
		end
		if #runs == 0 then
			-- an empty line keeps its height in the style of its line break
			local t = text(line.eol, "", not autoW)
			t.content = " "
			table.insert(col.children, t)
		elseif n == 1 then
			table.insert(col.children, text(runs[1].style, runs[1].text, not autoW))
		elseif autoW then
			local r = row(runs)
			serial += 1
			r.id = self:newId(out.id .. "_l" .. serial)
			r.name = out.name
			table.insert(col.children, r)
		else
			local whole = ""
			for _, r in runs do
				whole ..= r.text
			end
			local t = text(most(runs), whole, true)
			keepRuns(t, runs)
			table.insert(col.children, t)
			flattened = true
		end
	end
	self:note("rich-text-lines", "Mixed text over several lines becomes a column of lines", source)
	if flattened then
		self:note("rich-text", "Mixed styles inside a wrapping line use its most used style; the runs stay in the layer's data", source)
	end
	return col
end

function Conv:node(src, parent, prefix, inInstance)
	local node = { props = table.clone(src.props), children = src.children, parent = src.parent }
	local p = node.props
	if p.visible == false and not self.keepHidden then
		self.report.hidden += 1
		-- hidden layers still come along, disabled, unless this is a whole hidden subtree we drop
	end
	local source = gid(p.guid)
	local symbolId, unresolved
	if p.type == "INSTANCE" then
		self:resolveNodeVars(node, p.parameterConsumptionMap and p.parameterConsumptionMap.entries)
		for _, ref in p.componentPropRefs or {} do
			if ref.defID and ref.componentPropNodeField then
				self:resolveNodeVars(node, { { variableField = ref.componentPropNodeField,
					variableData = { value = { propRefValue = { defId = ref.defID } } } } })
			end
		end
		local sid = if gid(p.overriddenSymbolID) then p.overriddenSymbolID else (p.symbolData and p.symbolData.symbolID)
		symbolId = gid(sid)
		local sym = symbolId and self.ctx.nodes[symbolId]
		if sym then
			local copy = self:clone(sym)
			local ov = p.symbolData and p.symbolData.symbolOverrides or {}
			local der = p.derivedSymbolData or {}
			for _, c in copy.children or {} do
				c.parent = node
				self:applyOverrides(c, ov, der)
			end
			node.children = copy.children
			if not parent and gid(p.overriddenSymbolID) then
				local name, fills, strokes = p.name, p.fillPaints, p.strokePaints
				self:swapInstance(node, p.overriddenSymbolID)
				p = node.props
				p.name, p.fillPaints, p.strokePaints = name, fills, strokes
			else
				-- the instance's own frame keeps the component's look unless overridden
				for k, v in sym.props do
					if p[k] == nil and k ~= "guid" and k ~= "parentIndex" and k ~= "key" then
						p[k] = deep(v)
					end
				end
			end
			p.type = "FRAME"
			self.report.instances += 1
		else
			unresolved = true
			p.type = "FRAME"
			self:note("component-missing", "Component links the file doesn't contain kept as frames", source)
			table.insert(self.report.unresolved, { id = source, name = p.name, component = symbolId })
		end
	end
	self:resolveNodeVars(node, p.parameterConsumptionMap and p.parameterConsumptionMap.entries)
	local out = { id = self:newId(figId(p.guid, prefix)) }
	local t = p.type
	if p.transform then
		local m = p.transform
		local a, b, c, d = m.m00 or 1, m.m10 or 0, m.m01 or 0, m.m11 or 1
		local neg = a * d - b * c < 0
		local sx = sqrt(a * a + b * b) * (if neg then -1 else 1)
		local sy = sqrt(c * c + d * d)
		local r = atan2(b, a)
		if neg then
			r = atan2(-b, -a)
		end
		local cr, sr = cos(r), sin(r)
		local ea, eb, ec, ed = abs(sx) * cr, abs(sx) * sr, -abs(sy) * sr, abs(sy) * cr
		out.x, out.y = round(m.m02 or 0, 3), round(m.m12 or 0, 3)
		if abs(a - ea) > 1e-6 or abs(b - eb) > 1e-6 then
			out.flipX = true
		end
		if abs(c - ec) > 1e-6 or abs(d - ed) > 1e-6 then
			out.flipY = true
		end
		if abs(r) > 1e-9 then
			out.rotation = round(-math.deg(r), 4)
		end
	end
	if p.name and p.name ~= "" then
		out.name = p.name
	end
	if p.visible == false then
		out.enabled = false
	end
	if p.opacity ~= nil and p.opacity < 1 then
		out.opacity = round(p.opacity, 4)
	end
	self:applyStyles(p, node)
	if p.stackPositioning == "ABSOLUTE" and node.parent and (node.parent.props.stackMode == "HORIZONTAL" or node.parent.props.stackMode == "VERTICAL") then
		out.layoutPosition = "absolute"
	end
	local fills = self:fills(p.fillPaints, p.size)
	local fx = self:effects(p.effects)
	local hasSize = p.size ~= nil
	local function size(kind)
		if not hasSize then
			return
		end
		out.width = sized(sizing(node, "h"), p.size.x)
		out.height = sized(sizing(node, "v"), p.size.y)
		if kind == "nofit" then
			-- fit_content needs a layout on the node itself
			if type(out.width) == "string" and out.width:match("^fit") then
				out.width = round(p.size.x, 3)
			end
			if type(out.height) == "string" and out.height:match("^fit") then
				out.height = round(p.size.y, 3)
			end
		end
	end
	local recurse = true
	if t == "FRAME" or t == "SYMBOL" or t == "SECTION" or t == "COMPONENT_SET" then
		if p.resizeToFit and not unresolved then
			out.type = "group"
			out.effect = fx
		else
			out.type = "frame"
			local grid = layout(out, p)
			if grid == "grid" then
				out.layout = "none"
				self:note("grid", "Grid auto layout is placed absolutely", source)
			elseif grid == "wrap" then
				self:note("wrap", "Wrapping auto layout keeps Figma's positions, without auto layout", source)
			end
			size(if out.layout == "none" then "nofit" else nil)
			out.clip = not (p.frameMaskDisabled == true)
			if out.clip == false then
				out.clip = nil
			end
			out.fill, out.effect = fills, fx
			self:strokes(out, p)
			corners(out, p)
			if (p.cornerSmoothing or 0) > 0 and out.cornerRadius then
				self:note("smoothing", "Smooth corners are drawn as round corners", source)
			end
			if t == "SYMBOL" and not inInstance then
				out.reusable = true
				self.report.components += 1
			end
			if t == "SECTION" then
				self:note("section", "Sections become frames", source)
			end
		end
		if symbolId then
			out.metadata = { type = "figma", component = symbolId, unresolved = if unresolved then true else nil,
				componentKey = self:identity(symbolId) }
		end
	elseif t == "GROUP" then
		out.type = "group"
		out.effect = fx
	elseif t == "BOOLEAN_OPERATION" or t == "STAR" or (t == "VECTOR" and not (p.vectorData and p.vectorData.vectorNetworkBlob ~= nil)) then
		local geom = {}
		local winding
		for _, g in p.fillGeometry or {} do
			local blob = self.ctx.blobs[(g.commandsBlob or -1) + 1]
			local d = blob and M.commandsPath(blob.bytes)
			if d then
				table.insert(geom, d)
				winding = winding or g.windingRule
			end
		end
		if #geom > 0 then
			out.type = "path"
			out.geometry = table.concat(geom)
			if winding == "ODD" then
				out.fillRule = "evenodd"
			end
			size("nofit")
			if p.size and p.size.x > 0 and p.size.y > 0 then
				out.viewBox = { 0, 0, round(p.size.x, 3), round(p.size.y, 3) }
			end
			out.fill, out.effect = fills, fx
			self:strokes(out, p)
			recurse = false
			if t == "BOOLEAN_OPERATION" then
				self.report.booleans += 1
			end
		elseif t == "BOOLEAN_OPERATION" then
			out.type = "group"
			out.effect = fx
			self:note("boolean", "Boolean groups without stored geometry keep their parts", source)
		elseif t == "STAR" then
			out.type = "polygon"
			out.polygonCount = p.count or 5
			size("nofit")
			out.fill, out.effect = fills, fx
			self:strokes(out, p)
			self:note("star", "Stars without stored geometry become polygons", source)
		else
			self:note("vector-empty", "Vectors without geometry are left out", source)
			return nil
		end
	elseif t == "VECTOR" then
		out.type = "path"
		size("nofit")
		out.fill, out.effect = fills, fx
		self:strokes(out, p)
		local blob = self.ctx.blobs[p.vectorData.vectorNetworkBlob + 1]
		local net = blob and M.vectorNetwork(blob.bytes)
		if net then
			-- vertex corner radii: the vertex's style override, else the layer's
			local byStyle = {}
			for _, o in p.vectorData.styleOverrideTable or {} do
				if o.styleID and o.cornerRadius then
					byStyle[o.styleID] = o.cornerRadius
				end
			end
			local base = p.cornerRadius or 0
			local ns = p.vectorData.normalizedSize or p.size
			local w, h = p.size and p.size.x or 0, p.size and p.size.y or 0
			local scale = ns and ns.x > 0 and ns.y > 0 and w > 0 and h > 0
			local d, winding = M.networkPath(net, {
				sx = if scale then w / ns.x else 1,
				sy = if scale then h / ns.y else 1,
				radius = function(style)
					return byStyle[style] or base
				end,
			})
			out.geometry = d
			if winding == "ODD" then
				out.fillRule = "evenodd"
			end
			if scale then
				out.viewBox = { 0, 0, round(w, 3), round(h, 3) }
			elseif ns and ns.x > 0 and ns.y > 0 then
				out.viewBox = { 0, 0, round(ns.x, 3), round(ns.y, 3) }
			end
			if (p.cornerSmoothing or 0) > 0 and (base > 0 or next(byStyle)) then
				self:note("smoothing", "Smooth corners are drawn as round corners", source)
			end
		else
			self:note("vector-bad", "Unreadable vector data", source)
			return nil
		end
	elseif t == "TEXT" then
		out.type = "text"
		self:textStyle(out, p, p)
		local chars = p.textData and p.textData.characters
		if chars and chars ~= "" then
			out.content = caseOf(chars, p.textCase)
		end
		out.textAlign = ({ CENTER = "center", RIGHT = "right", JUSTIFIED = "justify" })[p.textAlignHorizontal]
		out.textAlignVertical = ({ CENTER = "middle", BOTTOM = "bottom" })[p.textAlignVertical]
		local grow = p.textAutoResize or "NONE"
		if hasSize then
			if grow == "NONE" then
				out.textGrowth = "fixed-width-height"
				size("nofit")
			elseif grow == "HEIGHT" then
				out.textGrowth = "fixed-width"
				size("nofit")
				out.height = nil
			end
		end
		out.fill, out.effect = fills, fx
		self:strokes(out, p)
		local mixed = self:textRuns(out, p, source)
		if mixed then
			out = mixed
		end
	elseif t == "RECTANGLE" or t == "ROUNDED_RECTANGLE" or t == "ELLIPSE" or t == "REGULAR_POLYGON" or t == "LINE" then
		out.type = ({ RECTANGLE = "rectangle", ROUNDED_RECTANGLE = "rectangle", ELLIPSE = "ellipse", REGULAR_POLYGON = "polygon", LINE = "line" })[t]
		size("nofit")
		if t == "LINE" then
			out.height = 0
		end
		if t == "ELLIPSE" and p.arcData then
			local arc = p.arcData
			if arc.innerRadius and arc.innerRadius ~= 0 then
				out.innerRadius = round(arc.innerRadius, 4)
			end
			local s = math.deg(arc.startingAngle or 0)
			if s ~= 0 then
				out.startAngle = round(-s, 4)
			end
			if arc.endingAngle ~= nil then
				local sweep = s - math.deg(arc.endingAngle)
				if abs(abs(sweep) - 360) > 1e-3 then
					out.sweepAngle = round(sweep, 4)
				end
			end
		end
		if p.count ~= nil and t == "REGULAR_POLYGON" then
			out.polygonCount = p.count
		end
		out.fill, out.effect = fills, fx
		self:strokes(out, p)
		if t ~= "ELLIPSE" and t ~= "LINE" then
			corners(out, p)
			if (p.cornerSmoothing or 0) > 0 and out.cornerRadius then
				self:note("smoothing", "Smooth corners are drawn as round corners", source)
			end
		end
	else
		self:note("type-" .. tostring(t), tostring(t):lower():gsub("_", " ") .. " layers are left out", source)
		return nil
	end
	if p.mask then
		out.fill, out.stroke = nil, nil
		self:note("mask", "Masks are drawn as plain layers", source)
	end
	if p.__fillStyle and self.styleVars then
		local name = self:styleVar(p.__fillStyle)
		if name and type(out.fill) == "string" then
			out.fill = "$" .. name
		end
	end
	if recurse and node.children and out.type ~= "line" then
		local kids = {}
		local childPrefix = if inInstance or symbolId then out.id .. "-" else prefix
		for _, c in node.children do
			c.parent = node
			local k = self:node(c, node, childPrefix, inInstance or symbolId ~= nil)
			if k then
				table.insert(kids, k)
			end
		end
		if #kids > 0 then
			out.children = kids
		end
	end
	-- The Figma layer id survives the new ids a paste gives (metadata.figma).
	if source and out.type ~= "page" then
		out.metadata = out.metadata or { type = "figma" }
		-- inside an instance, Figma's own form: I<instance>;<layer>
		local path = {}
		for a, b in string.gmatch(prefix or "", "f(%d+)_(%d+)[_%d]*%-") do
			table.insert(path, a .. ":" .. b)
		end
		out.metadata.figma = if #path > 0 then "I" .. table.concat(path, ";") .. ";" .. source else source
		if out.reusable then
			out.metadata.figmaKey = self:identity(source)
		end
	end
	self.report.layers += 1
	if self.yield then
		self.tick += 1
		if self.tick % 500 == 0 then
			self.yield()
		end
	end
	return out
end

-- A fill style with one visible solid paint becomes a document variable.
function Conv:styleVar(style)
	local paints = style.fillPaints
	if type(paints) ~= "table" or #paints ~= 1 or paints[1].type ~= "SOLID" or paints[1].visible == false then
		return nil
	end
	local name = (style.name or "Color"):gsub("^%s+", ""):gsub("%s+$", ""):gsub("[^%w%-_%./]+", "-")
	if name == "" or name == "-" then
		name = "Color"
	end
	local value = colorHex(paints[1].color, paints[1].opacity or 1)
	local have = self.vars[name]
	if have and have.value ~= value then
		local k = 2
		while self.vars[name .. " " .. k] and self.vars[name .. " " .. k].value ~= value do
			k += 1
		end
		name = name .. " " .. k
	end
	if not self.vars[name] then
		self.vars[name] = { type = "color", value = value }
		self.report.styles += 1
	end
	return name
end

-- Converts chosen pages (indexes into ctx.pages; all when nil).
-- opts: images = { [sha1 hex] = url }, yield, styleVars (default true),
--       pageIds = { [index] = page id } to reuse.
-- ── linked instances ─────────────────────────────────────────────────────
-- Instances are converted as expanded copies. When the main component came
-- along too, an instance whose layers line up with it (same layers, by
-- Figma id) becomes a file ref, its differences as overrides; anything else
-- stays a copy. A paste gives new ids: the service points refs at them (relink).

local LINK_SKIP = { id = true, children = true, metadata = true, reusable = true, type = true }

local function same(a, b)
	if a == b then
		return true
	end
	if type(a) ~= "table" or type(b) ~= "table" then
		return false
	end
	for k, v in a do
		if not same(v, b[k]) then
			return false
		end
	end
	for k in b do
		if a[k] == nil then
			return false
		end
	end
	return true
end

-- The layer a node was converted from, without the instance path.
local function layerOf(n, i)
	local f = type(n.metadata) == "table" and n.metadata.figma
	if type(f) == "string" then
		return f:match("([^;]+)$")
	end
	return "#" .. i
end

-- Props of `inst` that differ from `main`; nil when it can't be said with
-- overrides (a prop the instance drops, another type).
local function diff(inst, main, root)
	if inst.type ~= main.type then
		return nil
	end
	local d = {}
	for k, v in inst do
		if not LINK_SKIP[k] and not same(v, main[k]) then
			d[k] = deep(v)
		end
	end
	for k in main do
		if not LINK_SKIP[k] and inst[k] == nil and not (root and (k == "x" or k == "y" or k == "rotation")) then
			return nil
		end
	end
	return d
end

-- Overrides for the layers under `inst` against `main`'s, keyed by the main
-- layer's id; false when the layers don't line up.
local function overrides(inst, main, into)
	local a, b = inst.children or {}, main.children or {}
	if #a ~= #b then
		return false
	end
	for i, c in a do
		local m = b[i]
		if layerOf(c, i) ~= layerOf(m, i) then
			return false
		end
		local d = diff(c, m, false)
		if d == nil then
			return false
		end
		if next(d) then
			into[m.id] = d
		end
		if not overrides(c, m, into) then
			return false
		end
	end
	return true
end

function Conv:link(pages)
	local mains = {}
	local function index(n)
		if n.reusable and type(n.metadata) == "table" and n.metadata.figma then
			mains[n.metadata.figma] = n
		end
		for _, c in n.children or {} do
			index(c)
		end
	end
	for _, p in pages do
		index(p)
	end
	local linked, kept = 0, 0
	local function visit(list)
		for i, n in list do
			local meta = type(n.metadata) == "table" and n.metadata
			local main = meta and not meta.unresolved and meta.component and mains[meta.component]
			if main and main ~= n then
				local root = diff(n, main, true)
				local desc = {}
				if root and overrides(n, main, desc) then
					local ref = root
					ref.id, ref.type, ref.ref = n.id, "ref", main.id
					-- its own place and name, even where they match the component's
					ref.x, ref.y, ref.name = n.x, n.y, n.name
					ref.metadata = meta
					ref.descendants = if next(desc) then desc else nil
					list[i] = ref
					linked += 1
				else
					kept += 1
					self:note("instance-copy", "Instances that differ from their component in layers stay copies", meta.figma)
					visit(n.children or {})
				end
			elseif not n.reusable then
				if meta and meta.component and not meta.unresolved and not main then
					-- for the service to look for in the design
					table.insert(self.report.seek, { id = n.id, key = meta.componentKey, component = meta.component })
				end
				-- a component's own instances stay part of it
				visit(n.children or {})
			end
		end
	end
	for _, p in pages do
		visit(p.children or {})
	end
	self.report.linked, self.report.copies = linked, kept
end

function M.convert(ctx, chosen, opts)
	opts = opts or {}
	local self = setmetatable({
		ctx = ctx, images = opts.images or {}, used = {}, missing = {}, ids = {}, fonts = {}, vars = {},
		yield = opts.yield, tick = 0, styleVars = opts.styleVars ~= false, fileKey = opts.fileKey,
		clipboard = opts.clipboard,
		report = { notes = {}, byCode = {}, unresolved = {}, layers = 0, hidden = 0, instances = 0, components = 0,
			booleans = 0, styles = 0, pages = {}, seek = {} },
	}, Conv)
	local list = chosen
	if not list then
		list = {}
		for i in ctx.pages do
			table.insert(list, i)
		end
	end
	local pages = {}
	for _, i in list do
		local page = ctx.pages[i]
		if page then
			local pid = self:newId("page-" .. figId(page.props.guid))
			local kids = {}
			for _, c in page.children or {} do
				local n = self:node(c, nil, nil, false)
				if n then
					table.insert(kids, n)
				end
			end
			table.insert(pages, { type = "page", id = pid, name = page.props.name or ("Page " .. i), children = kids })
			table.insert(self.report.pages, { id = pid, name = page.props.name, figma = gid(page.props.guid), layers = #kids })
		end
	end
	if opts.link then
		self:link(pages)
	end
	local doc = { version = "2.26", children = pages }
	if next(self.vars) then
		doc.variables = self.vars
	end
	local report = self.report
	report.byCode = nil
	report.images = {}
	for hex, url in self.used do
		table.insert(report.images, { hash = hex, url = url, missing = self.missing[hex] == true })
	end
	table.sort(report.images, function(a, b)
		return a.hash < b.hash
	end)
	report.fonts = {}
	for f in self.fonts do
		table.insert(report.fonts, f)
	end
	table.sort(report.fonts)
	local missing = 0
	for _ in self.missing do
		missing += 1
	end
	if missing > 0 then
		table.insert(report.notes, { code = "images-missing", count = missing, ids = {},
			message = "Pictures the file doesn't include can be linked afterwards" })
	end
	return doc, report
end

M.same, M.deep = same, deep

-- Adds to a finished report's notes.
function M.note(report, code, message, id)
	local row
	for _, r in report.notes do
		row = if r.code == code then r else row
	end
	if not row then
		row = { code = code, message = message, count = 0, ids = {} }
		table.insert(report.notes, row)
	end
	row.count += 1
	if id and #row.ids < 20 then
		table.insert(row.ids, id)
	end
end

-- Short human lines for toasts and the report panel.
function M.summary(report): { string }
	local out = {}
	local pages = #report.pages
	table.insert(out, fmt("%d %s, %d layers", pages, if pages == 1 then "page" else "pages", report.layers))
	if (report.linked or 0) > 0 then
		local n = report.linked
		table.insert(out, fmt("%d %s linked to %s", n, if n == 1 then "instance" else "instances", if n == 1 then "its component" else "their components"))
	end
	for _, n in report.notes do
		table.insert(out, if n.count > 1 then fmt("%s (%d)", n.message, n.count) else n.message)
	end
	return out
end

return M
