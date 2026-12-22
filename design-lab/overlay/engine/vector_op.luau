--!nonstrict
local SavedNames = require("./saved_names")
-- (design-lab vector pen, lane 07) The `vector` hand edit (engine/ops.luau
-- runs it as RUN.vector): writes a path's points, winding and viewBox in one
-- undo step, turning a rectangle, ellipse, polygon or icon into a path in place
-- (same id, name, paints, effects, position and interactions).
--
-- { op = "vector", id, geometry?, viewBox?, width?, height?, dx?, dy?,
--   auto?, fillRule? ("nonzero" | "evenodd"), icon? (an icon's paint as
--   vector_path.from_icon gives it: { kind, thickness?, cap?, join? }) }
-- `dx`, `dy` move the layer (parent units) so a refitted box keeps the
-- points where they were. `auto` true: the viewBox follows the geometry
-- (the reference editor exports it without one); false: it stays as given (`[KEY].vbFixed`).

local U = require("./util")
local V = require("../tab/vector_path")

local SHAPE_KEYS = { cornerRadius = true, startAngle = true, sweepAngle = true, innerRadius = true, polygonCount = true }
local MAX_GEOMETRY = 1024 * 1024

local function fail(msg: string)
	error({ draft_error = msg }, 0)
end

local function finite(v: any): boolean
	return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

return function(draft: any, op: any, _made: any)
	local id = op.id
	if type(id) ~= "string" then
		fail("vector needs the layer's id")
	end
	if string.find(id, "/", 1, true) then
		fail(`"{id}" is inside an Instance: detach it to edit its points`)
	end
	local f = draft:find(id)
	if not f then
		fail(`no node has the id "{id}"`)
	end
	local node = f.node
	if not V.CONVERTIBLE[node.type] then
		fail(`a {tostring(node.type)} has no points to edit`)
	end
	local props: { [string]: any } = {}
	if op.geometry ~= nil then
		if type(op.geometry) ~= "string" or #op.geometry > MAX_GEOMETRY then
			fail("geometry is SVG path data up to 1 MiB")
		end
		local _, err = V.parse(op.geometry)
		if err then
			fail(`geometry doesn't parse: {err}`)
		end
		props.geometry = op.geometry
	elseif node.type ~= "path" then
		fail("a shape becomes a path with its geometry")
	end
	if op.viewBox ~= nil then
		local vb = op.viewBox
		if type(vb) ~= "table" or #vb ~= 4 or not (finite(vb[1]) and finite(vb[2]) and finite(vb[3]) and finite(vb[4])) or vb[3] <= 0 or vb[4] <= 0 then
			fail("viewBox is { x, y, width, height } with a positive size")
		end
		props.viewBox = { vb[1], vb[2], vb[3], vb[4] }
	end
	for _, k in { "width", "height" } do
		local v = op[k]
		if v ~= nil then
			if not finite(v) or v <= 0 then
				fail(`{k} is a positive number`)
			end
			props[k] = v
		end
	end
	if op.fillRule ~= nil then
		if op.fillRule == "evenodd" then
			props.fillRule = "evenodd"
		elseif op.fillRule == "nonzero" then
			props.fillRule = U.NULL
		else
			fail('fillRule is "nonzero" or "evenodd"')
		end
	end
	local dx, dy = op.dx, op.dy
	if (dx ~= nil and not finite(dx)) or (dy ~= nil and not finite(dy)) then
		fail("dx and dy are numbers")
	end
	if (dx and dx ~= 0) or (dy and dy ~= 0) then
		props.x = U.num(node.x, 0) + (dx or 0)
		props.y = U.num(node.y, 0) + (dy or 0)
	end
	-- An icon in place: its colour paints the path as the icon was painted
	-- (stroked icons: a centred stroke of the icon's width), its icon keys
	-- and the format's icon form go.
	if node.type == "icon" then
		local st = op.icon
		if type(st) ~= "table" or (st.kind ~= "stroke" and st.kind ~= "fill") then
			fail('an icon becomes a path with its paint (icon.kind "stroke" or "fill")')
		end
		local paint = if node.fill ~= nil then U.deep_copy(node.fill) else "#000000"
		if st.kind == "stroke" then
			if not finite(st.thickness) or st.thickness <= 0 then
				fail("icon.thickness is a positive number")
			end
			node.stroke = {
				fill = paint,
				thickness = st.thickness,
				align = "center",
				cap = if st.cap == "round" or st.cap == "square" then st.cap else nil,
				join = if st.join == "round" or st.join == "bevel" then st.join else nil,
			}
			node.fill = nil
		end
		for _, k in { "icon", "weight", "library", "iconFontFamily", "iconFontName" } do
			node[k] = nil
		end
		local file_fields = node[SavedNames.KEY]
		if type(file_fields) == "table" then
			if file_fields.type == "icon_font" then
				file_fields.type = nil
			end
			if type(file_fields.keep) == "table" then
				file_fields.keep.icon = nil
				if next(file_fields.keep) == nil then
					file_fields.keep = nil
				end
			end
			node[SavedNames.KEY] = if next(file_fields) ~= nil then file_fields else nil
		end
	end
	-- A shape in place: the same node, now a path (Update can't change a
	-- type, so it changes here, before the rest goes through Update).
	if node.type ~= "path" then
		node.type = "path"
		for k in SHAPE_KEYS do
			node[k] = nil
		end
		if props.viewBox == nil then
			local w, h = U.num(node.width, 0), U.num(node.height, 0)
			props.viewBox = { 0, 0, if w > 0 then w else 1, if h > 0 then h else 1 }
		end
	end
	draft:update(id, props)
	-- A file line (imported as a path, engine/design_file.luau stashes type "line")
	-- whose points changed is a path from now on: the format's line has no points
	-- of its own, so exporting it as a line would drop the edit.
	local pst = node[SavedNames.KEY]
	if props.geometry ~= nil and type(pst) == "table" and pst.type == "line" then
		local kept = type(pst.keep) == "table" and pst.keep.geometry
		if not (type(kept) == "table" and kept.w == node.geometry) then
			pst.type = nil
			if type(pst.keep) == "table" then
				pst.keep.geometry = nil
				if next(pst.keep) == nil then
					pst.keep = nil
				end
			end
			node[SavedNames.KEY] = if next(pst) ~= nil then pst else nil
		end
	end
	-- the format's form of the viewBox, kept beside the node (engine/design_file.luau
	-- writes "no viewBox" back while it still equals `keep.viewBox.w`).
	if op.auto ~= nil then
		local st = if type(node[SavedNames.KEY]) == "table" then node[SavedNames.KEY] else {}
		local vb = node.viewBox
		if op.auto == true then
			st.vbFixed = nil
			if type(vb) == "table" then
				st.keep = if type(st.keep) == "table" then st.keep else {}
				st.keep.viewBox = { w = { vb[1], vb[2], vb[3], vb[4] }, p = {} }
			end
		else
			st.vbFixed = true
			if type(st.keep) == "table" then
				st.keep.viewBox = nil
				if next(st.keep) == nil then
					st.keep = nil
				end
			end
		end
		node[SavedNames.KEY] = if next(st) ~= nil then st else nil
	end
end
