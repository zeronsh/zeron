--!nocheck
-- Converted layers against the Figma nodes they came from (real_test.luau).
-- For every layer whose metadata.figma is a plain Figma id (not inside an
-- instance), compares type, name, visibility, opacity, place, size, a single
-- solid fill, text and font, and the order of its children.
local M = {}

local TYPES = {
	FRAME = { frame = true, group = true }, SYMBOL = { frame = true, group = true }, SECTION = { frame = true },
	COMPONENT_SET = { frame = true, group = true }, INSTANCE = { ref = true, frame = true, group = true },
	GROUP = { group = true }, TEXT = { text = true, frame = true }, RECTANGLE = { rectangle = true },
	ROUNDED_RECTANGLE = { rectangle = true }, ELLIPSE = { ellipse = true }, LINE = { line = true },
	REGULAR_POLYGON = { polygon = true }, VECTOR = { path = true }, BOOLEAN_OPERATION = { path = true },
	STAR = { path = true, polygon = true },
}

local function r3(v)
	return math.floor(v * 1000 + 0.5) / 1000
end
local function num(v)
	if type(v) == "number" then
		return v
	end
	if type(v) == "string" then
		return tonumber(v:match("%(([%-%d%.]+)%)"))
	end
	return nil
end

function M.compare(Convert, ctx, doc)
	local out = { checked = 0, props = 0, issues = {} }
	local function issue(id, what, want, got)
		table.insert(out.issues, `{id} {what}: want {tostring(want)}, got {tostring(got)}`)
	end
	local function same(id, what, want, got)
		out.props += 1
		if want ~= got then
			issue(id, what, want, got)
		end
	end
	local function visit(n)
		local f = type(n.metadata) == "table" and n.metadata.figma
		local raw = type(f) == "string" and f:match("^%d+:%d+$") and ctx.nodes[f]
		if raw then
			local p = raw.props
			out.checked += 1
			local kinds = TYPES[p.type]
			if kinds then
				out.props += 1
				if not kinds[n.type] then
					issue(f, "type", p.type, n.type)
				end
			end
			if p.name and p.name ~= "" then
				same(f, "name", p.name, n.name)
			end
			same(f, "visible", p.visible ~= false, n.enabled ~= false)
			if p.opacity and p.opacity < 1 then
				same(f, "opacity", r3(p.opacity), n.opacity and r3(n.opacity))
			end
			local m = p.transform
			if m and math.abs(m.m10 or 0) < 1e-9 and math.abs(m.m01 or 0) < 1e-9 and (m.m00 or 1) > 0 and (m.m11 or 1) > 0 then
				same(f, "x", r3(m.m02 or 0), n.x and r3(n.x) or 0)
				same(f, "y", r3(m.m12 or 0), n.y and r3(n.y) or 0)
			end
			if p.size and n.type ~= "path" and n.type ~= "line" and n.type ~= "ref" then
				local w, h = num(n.width), num(n.height)
				if w then
					same(f, "width", r3(p.size.x), r3(w))
				end
				if h and n.type ~= "text" then
					same(f, "height", r3(p.size.y), r3(h))
				end
			end
			local fills = {}
			for _, paint in p.fillPaints or {} do
				if paint.visible ~= false then
					table.insert(fills, paint)
				end
			end
			if #fills == 1 and fills[1].type == "SOLID" and n.type ~= "group" and n.type ~= "ref" and n.type ~= "frame" or
				(#fills == 1 and fills[1].type == "SOLID" and n.type == "frame" and p.type ~= "TEXT") then
				same(f, "fill", Convert.colorHex(fills[1].color, fills[1].opacity or 1), n.fill)
			end
			if p.type == "TEXT" and n.type == "text" then
				local chars = p.textData and p.textData.characters
				if chars and p.textCase ~= "UPPER" and p.textCase ~= "LOWER" then
					same(f, "content", chars, n.content)
				end
				if p.fontSize then
					same(f, "fontSize", r3(p.fontSize), n.fontSize)
				end
				if p.fontName and p.fontName.family then
					same(f, "fontFamily", p.fontName.family, n.fontFamily)
				end
			end
			-- hierarchy: the children Figma has, in Figma's order (instances: their own layers)
			if raw.children and type(n.children) == "table" and p.type ~= "INSTANCE" and p.type ~= "TEXT" then
				local want, got = {}, {}
				for _, c in raw.children do
					table.insert(want, Convert.gid(c.props.guid))
				end
				for _, c in n.children do
					local cf = type(c.metadata) == "table" and c.metadata.figma
					table.insert(got, cf or "?")
				end
				same(f, "children", table.concat(want, ","), table.concat(got, ","))
			end
		end
		for _, c in n.children or {} do
			visit(c)
		end
	end
	for _, pg in doc.children do
		for _, c in pg.children do
			visit(c)
		end
	end
	return out
end

return M
