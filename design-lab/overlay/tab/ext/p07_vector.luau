--!nonstrict
local SavedNames = require("../../engine/saved_names")
-- (design-lab vector pen, lane 07) The Vector section under Properties and
-- the palette's point editing actions (reports/CONTRACT-01.md §3).
--
-- One path, rectangle, ellipse or polygon selected: Edit points (Enter) or
-- Done; a path's winding (Nonzero | Even-odd) and viewBox (Auto | Fixed,
-- X Y W H when fixed); a shape's Convert to path. While points are edited:
-- the selected point's X Y in the layer, its type (Corner, Mirror, Angle,
-- Free) and Join, Straighten, Cut, Delete.
local ui = require("../pointer").ui
local V = require("../vector_path")
local VE = require("../vector_edit")

local SHAPES = { rectangle = true, ellipse = true, polygon = true }

-- The layer as the board has it (nil when unknown).
local function item_of(ctx: any, id: string): any?
	local api = ctx.api()
	local ix = api and api.index and api.index:peek()
	local n = ix and ix.by and ix.by[id]
	return if n and type(n.it) == "table" then n else nil
end

-- Whether the layer's points can be edited (why not), and its board type.
-- An Instance shows its Component's resolved type (a rectangle, a path),
-- so the type alone isn't enough: VE.editable_item turns down Instances,
-- missing ones and layers inside them, and keeps a Component's own layers.
local function vector_ok(ctx: any, id: string?): (boolean, string?, string?)
	if type(id) ~= "string" then
		return false, nil, nil
	end
	local n = item_of(ctx, id)
	if not n then
		return false, nil, nil
	end
	local ok, why = VE.editable_item(id, n.it)
	return ok, why, n.it.t
end

-- The layer being edited, when the session still stands for it: its layer
-- is on the board, can be edited and is selected (or nothing is). A
-- session left behind by a selection, an undo or a delete counts as none.
local function live_edit(ctx: any, ids: { string }?): string?
	local ctl = VE.active
	local eid = ctl and ctl.editing_id()
	if type(eid) ~= "string" or not vector_ok(ctx, eid) then
		return nil
	end
	if ids and #ids > 0 and not table.find(ids, eid) then
		return nil
	end
	return eid
end

local function box_of(ctx: any, id: string): (number?, number?)
	local api = ctx.api()
	local ix = api and api.index and api.index:peek()
	local n = ix and ix.by and ix.by[id]
	if n and n.it and n.it.box then
		return n.it.box.w, n.it.box.h
	end
	return nil, nil
end

local function editable_type(t: string?): boolean
	return t == "path" or (t ~= nil and SHAPES[t] == true)
end

-- The ops that refit a path's viewBox to its points (auto) or keep it
-- (fixed), from the file's node.
local function viewbox_op(node: any, id: string, auto: boolean, bw: number?, bh: number?): any?
	if type(node) ~= "table" or node.type ~= "path" then
		return nil
	end
	local w = tonumber(node.width) or bw or 1
	local h = tonumber(node.height) or bh or 1
	local vb = V.view_of(node.viewBox, w, h)
	if not auto then
		return { op = "vector", id = id, viewBox = vb, auto = false }
	end
	local path, err = V.parse(node.geometry or "")
	if err or V.count_points(path) == 0 then
		return nil
	end
	local fit = V.refit(path, vb, w, h, true, tonumber(node.rotation) or 0, node.flipX == true, node.flipY == true)
	return { op = "vector", id = id, geometry = fit.geometry, viewBox = fit.viewBox, width = fit.width, height = fit.height, dx = fit.dx, dy = fit.dy, auto = true }
end

-- A shape as a path, in place.
local function convert_op(node: any, id: string, bw: number?, bh: number?): any?
	if type(node) ~= "table" or not SHAPES[node.type] then
		return nil
	end
	local w = tonumber(node.width) or bw
	local h = tonumber(node.height) or bh
	if not w or not h or w <= 0 or h <= 0 then
		return nil
	end
	local path = V.from_shape(node, w, h)
	if not path then
		return nil
	end
	local fit = V.refit(path, { 0, 0, w, h }, w, h, true, tonumber(node.rotation) or 0, node.flipX == true, node.flipY == true)
	return { op = "vector", id = id, geometry = fit.geometry, viewBox = fit.viewBox, width = fit.width, height = fit.height, dx = fit.dx, dy = fit.dy, auto = true }
end

-- Reads the node, then edits with what `make(node)` returns.
local function with_node(ctx: any, id: string, label: string, make: (node: any) -> any?)
	ctx.source.node(id, function(info: any?)
		local node = info and info.node
		local op, why = nil, nil
		if node then
			op, why = make(node)
		end
		if op then
			ctx.edit({ op }, label)
		else
			ctx.toast(if type(why) == "string" then why else `{label} isn't available for this layer`, nil, "danger")
		end
	end)
end

-- An icon as a path, in place, from its drawing on the board (`item`).
local function icon_op(node: any, item: any, id: string): (any?, string?)
	if type(node) ~= "table" or node.type ~= "icon" then
		return nil, nil
	end
	local w = tonumber(node.width) or (item and item.it.box.w)
	local h = tonumber(node.height) or (item and item.it.box.h)
	if not w or not h or w <= 0 or h <= 0 then
		return nil, "This icon has no size"
	end
	local path, style = V.from_icon(item and item.it.icon, w, h)
	if not path then
		return nil, style
	end
	local fit = V.refit(path, { 0, 0, w, h }, w, h, true, tonumber(node.rotation) or 0, node.flipX == true, node.flipY == true)
	return {
		op = "vector",
		id = id,
		geometry = fit.geometry,
		viewBox = fit.viewBox,
		width = fit.width,
		height = fit.height,
		dx = fit.dx,
		dy = fit.dy,
		auto = true,
		fillRule = style.rule,
		icon = { kind = style.kind, thickness = style.thickness, cap = style.cap, join = style.join },
	}, nil
end

-- Whether Convert to path takes the layer: a shape, or an icon (not one of
-- an Instance's), and why not.
local function convertible(ctx: any, id: string?): (boolean, string?, string?)
	if type(id) ~= "string" then
		return false, nil, nil
	end
	local n = item_of(ctx, id)
	if not n then
		return false, nil, nil
	end
	local ok, why = VE.editable_item(id, n.it)
	local t = n.it.t
	if why then
		return false, why, t
	end
	if t == "icon" then
		local box = n.it.box or {}
		local path, how = V.from_icon(n.it.icon, tonumber(box.w) or 0, tonumber(box.h) or 0)
		return path ~= nil, if path then nil else how, t
	end
	return ok and SHAPES[t] == true, nil, t
end

local function convert(ctx: any, id: string)
	local ok, why, t = convertible(ctx, id)
	if not ok then
		ctx.toast(why or "Select one rectangle, ellipse, polygon or icon")
		return
	end
	local bw, bh = box_of(ctx, id)
	local item = item_of(ctx, id)
	with_node(ctx, id, "Convert to path", function(nd)
		if t == "icon" then
			return icon_op(nd, item, id)
		end
		return convert_op(nd, id, bw, bh)
	end)
end

-- A path with its direction reversed (every contour), in place.
local function reverse_op(node: any, id: string): any?
	if type(node) ~= "table" or node.type ~= "path" or type(node.geometry) ~= "string" then
		return nil
	end
	local path, err = V.parse(node.geometry)
	if err or V.reverse_path(path) == 0 then
		return nil
	end
	return { op = "vector", id = id, geometry = V.serialize(path) }
end

local function enter(ctx: any, id: string)
	local ok, why = vector_ok(ctx, id)
	if not ok then
		ctx.toast(why or "Select one path or shape")
		return
	end
	local ctl = VE.for_id(id)
	if ctl then
		ctl.enter(id)
	else
		ctx.toast("Open the board to edit points")
	end
end

-- What the section shows of a node, in plain values only. UI state holds
-- nil, booleans, numbers, strings, lists, tables and elements, never
-- userdata, and a node from the service can carry some: a JSON null (an
-- unset fill on a page or a linked library's layer) arrives as userdata.
local function box4(v: any): { number }?
	if type(v) ~= "table" then
		return nil
	end
	local a, b, c, d = tonumber(v[1]), tonumber(v[2]), tonumber(v[3]), tonumber(v[4])
	if a and b and c and d then
		return { a, b, c, d }
	end
	return nil
end
local function summary(nd: any): any
	if type(nd) ~= "table" then
		return nil
	end
	local ok, auto = pcall(V.is_auto, nd)
	return {
		type = if type(nd.type) == "string" then nd.type else nil,
		fillRule = if nd.fillRule == "evenodd" then "evenodd" else "nonzero",
		viewBox = box4(nd.viewBox),
		width = tonumber(nd.width),
		height = tonumber(nd.height),
		auto = not ok or auto == true,
	}
end

local Section = function(p: { ctx: any, layer: string, t: string? }): Node
	local ctx, id = p.ctx, p.layer
	local L, Kit = ctx.L, ctx.Kit
	local node = ui.use_state(nil :: any)
	local _ = VE.panel and VE.panel:get()
	local did = ctx.source and ctx.source.did
	local changed = if type(did) == "string" then ui.state(`design.{did}.last_changed`, nil :: any) else nil
	ui.effect(function()
		if changed then
			local _ = changed:get() -- (read again after every change)
		end
		local live = true
		ctx.source.node(id, function(info: any?)
			if live and info and type(info.node) == "table" then
				node:set(summary(info.node))
			end
		end)
		return function()
			live = false
		end
	end)
	local n = node:get()
	local t = (n and n.type) or p.t
	local ctl = VE.active
	local editing = ctl ~= nil and ctl.editing_id() == id
	local s = editing and ctl.session() or nil
	if s and s.path and not s.converted then
		t = "path"
	end
	local body: { Node } = {}
	local function label_row(text: string, control: Node): Node
		return ui.row {
			w_full = true,
			h = 28,
			gap = 8,
			items = "center",
			ui.div { w = 64, shrink = 0, Kit.text(L, text, { color = L.muted, truncate = true }) },
			ui.div { grow = 1, min_w = 0, control },
		}
	end
	-- Edit points / Done
	table.insert(body, ui.row {
		w_full = true,
		gap = 6,
		Kit.button(L, {
			id = "vector-edit-points",
			label = if editing then "Done" else "Edit points",
			icon = if editing then "check" else SavedNames.KEY,
			grow = 1,
			on_click = function()
				if editing then
					ctl.exit()
				else
					enter(ctx, id)
				end
			end,
		}),
		if t ~= "path" and not editing
			then Kit.button(L, {
				id = "vector-convert",
				label = "Convert to path",
				icon = "path",
				grow = 1,
				on_click = function()
					local bw, bh = box_of(ctx, id)
					with_node(ctx, id, "Convert to path", function(nd)
						return convert_op(nd, id, bw, bh)
					end)
				end,
			})
			else nil,
	})
	if t == "path" then
		local rule = if s then s.rule elseif n then n.fillRule else "nonzero"
		table.insert(body, label_row("Winding", Kit.seg(L, {
			value = function(): any
				return rule
			end,
			options = { { value = "nonzero", label = "Nonzero" }, { value = "evenodd", label = "Even-odd" } },
			commit = function(v: any)
				if editing then
					ctl.set_rule(v)
				else
					ctx.edit({ { op = "vector", id = id, fillRule = v } }, "Winding")
				end
				if n then
					local copy = table.clone(n)
					copy.fillRule = if v == "evenodd" then "evenodd" else "nonzero"
					node:set(copy)
				end
			end,
		})))
		table.insert(body, label_row("Direction", Kit.button(L, {
			id = "vector-reverse",
			label = "Reverse",
			icon = "swap",
			tip = "Reverse path direction",
			on_click = function()
				if editing then
					ctl.reverse()
				else
					with_node(ctx, id, "Reverse path direction", function(nd)
						return reverse_op(nd, id)
					end)
				end
			end,
		})))
		local auto = if s then s.auto else (n == nil or n.auto)
		table.insert(body, label_row("ViewBox", Kit.seg(L, {
			value = function(): any
				return if auto then "auto" else "fixed"
			end,
			options = { { value = "auto", label = "Auto" }, { value = "fixed", label = "Fixed" } },
			commit = function(v: any)
				local on = v == "auto"
				if editing then
					ctl.set_auto(on)
					return
				end
				local bw, bh = box_of(ctx, id)
				with_node(ctx, id, if on then "Auto viewBox" else "Fixed viewBox", function(nd)
					return viewbox_op(nd, id, on, bw, bh)
				end)
			end,
		})))
		if not auto and n then
			local bw, bh = box_of(ctx, id)
			local vb = V.view_of(n.viewBox, tonumber(n.width) or bw or 1, tonumber(n.height) or bh or 1)
			local function field(k: number, label: string, min: number?): Node
				return Kit.num(L, {
					id = `vector-viewbox-{string.lower(label)}`,
					label = label,
					tip = `ViewBox {label}`,
					min = min,
					get = function(): number?
						return vb[k]
					end,
					set = function(x: number)
						local nv = { vb[1], vb[2], vb[3], vb[4] }
						nv[k] = x
						if nv[3] <= 0 or nv[4] <= 0 then
							ctx.toast("The viewBox needs a positive size", nil, "danger")
							return
						end
						ctx.edit({ { op = "vector", id = id, viewBox = nv, auto = false } }, "ViewBox")
						local copy = table.clone(n)
						copy.viewBox = nv
						copy.auto = false
						node:set(copy)
					end,
				})
			end
			table.insert(body, Kit.pair(field(1, "X"), field(2, "Y")))
			table.insert(body, Kit.pair(field(3, "W", 0.001), field(4, "H", 0.001)))
		end
	end
	if editing and s and s.path then
		local np, nseg, nh = ctl.selection_counts()
		local px, py = ctl.point_xy()
		if px ~= nil then
			table.insert(body, Kit.pair(
				Kit.num(L, {
					id = "vector-point-x",
					label = "X",
					tip = "Point X",
					get = function(): number?
						return px
					end,
					set = function(x: number)
						ctl.set_point_xy(x, nil)
					end,
				}),
				Kit.num(L, {
					id = "vector-point-y",
					label = "Y",
					tip = "Point Y",
					get = function(): number?
						return py
					end,
					set = function(y: number)
						ctl.set_point_xy(nil, y)
					end,
				})
			))
			local mode = ctl.summary_mode() or "straight"
			table.insert(body, label_row("Point", Kit.seg(L, {
				value = function(): any
					return mode
				end,
				options = {
					{ value = "straight", label = "Corner", tip = "Corner: no handles" },
					{ value = "mirror", label = "Mirror", tip = "Mirrored handles" },
					{ value = "angle", label = "Angle", tip = "Mirrored angle, own lengths" },
					{ value = "free", label = "Free", tip = "Independent handles" },
				},
				commit = function(v: any)
					ctl.set_mode(v)
				end,
			})))
		end
		table.insert(body, ui.row {
			id = "vector-point-actions",
			w_full = true,
			gap = 4,
			Kit.icon_btn(L, { id = "vector-join", icon = "link", label = "Join points (Ctrl+J)", on_click = function()
				ctl.join()
			end }),
			Kit.icon_btn(L, { id = "vector-straighten", icon = "line", label = "Straighten segment (Ctrl+double-click)", on_click = function()
				ctl.straighten_selected()
			end }),
			Kit.icon_btn(L, { id = "vector-cut", icon = "minus", label = "Cut path (X)", on = s.cut == true, on_click = function()
				ctl.set_cut(not s.cut)
			end }),
			Kit.icon_btn(L, { id = "vector-select-all", icon = "target", label = "Select all points (Ctrl+A)", on_click = function()
				ctl.select_all()
			end }),
			ui.div { grow = 1 },
			Kit.icon_btn(L, { id = "vector-delete", icon = "trash", label = "Delete selected points, segments or handles", on_click = function()
				ctl.delete_selected()
			end }),
		})
		local _ = np + nseg + nh
	end
	return ui.div { id = "vector-inspector", w_full = true, Kit.section(L, "Vector", nil, body) }
end

-- Palette actions that need an editing session.
local function sel_of(ctx: any): { string }?
	local ok, ids = pcall(function()
		return ctx.selection and ctx.selection()
	end)
	return if ok and type(ids) == "table" then ids else nil
end

local function session_action(ctx: any, add: any, label: string, keys: { string }?, icon: string, run: (ctl: any) -> ())
	add({
		section = "Edit",
		label = label,
		icon = icon,
		keys = keys,
		why = function(): string?
			return if live_edit(ctx, sel_of(ctx)) then nil else "Edit a path's points first (Enter)"
		end,
		run = function()
			if VE.active and live_edit(ctx, sel_of(ctx)) then
				run(VE.active)
			end
		end,
	})
end

return {
	id = "07-vector-pen",
	inspector = function(ctx: any, ids: { string }): Node?
		local eid = live_edit(ctx, ids)
		local id = eid or (if #ids == 1 then ids[1] else nil)
		if not id then
			return nil
		end
		local ok, _, t = vector_ok(ctx, id)
		if not ok then
			return nil
		end
		return ui.component(Section)({ ctx = ctx, layer = id, t = t })
	end,
	actions = function(ctx: any, add: any)
		local function one(): (string?, string?)
			local ids = ctx.selection()
			if #ids ~= 1 then
				return nil, nil, nil
			end
			local ok, why, t = vector_ok(ctx, ids[1])
			return ids[1], if ok then t else nil, why
		end
		add({
			section = "Edit",
			label = "Edit points",
			icon = "pen",
			-- (no keys hint: Enter edits points on a path or shape from the
			-- canvas, and selects children on a group, lane 05's palette row)
			why = function(): string?
				local id, t, why = one()
				return if id and editable_type(t) then nil else why or "Select one path or shape"
			end,
			run = function()
				local id, t = one()
				if id and editable_type(t) then
					enter(ctx, id)
				end
			end,
		})
		session_action(ctx, add, "Finish editing points", nil, "check", function(ctl)
			ctl.exit()
		end)
		session_action(ctx, add, "Join points", { "Ctrl", "J" }, "link", function(ctl)
			ctl.join()
		end)
		session_action(ctx, add, "Straighten segment", nil, "line", function(ctl)
			ctl.straighten_selected()
		end)
		session_action(ctx, add, "Cut path", { "X" }, "minus", function(ctl)
			ctl.set_cut(true)
		end)
		session_action(ctx, add, "Select all points", { "Ctrl", "A" }, "target", function(ctl)
			ctl.select_all()
		end)
		session_action(ctx, add, "Smooth selected points", nil, "path", function(ctl)
			ctl.set_mode("mirror")
		end)
		session_action(ctx, add, "Make selected points corners", nil, "corners", function(ctl)
			ctl.set_mode("straight")
		end)
		add({
			section = "Edit",
			label = "Convert to path",
			icon = "path",
			why = function(): string?
				local ids = ctx.selection()
				if #ids ~= 1 then
					return "Select one rectangle, ellipse, polygon or icon"
				end
				local ok, why = convertible(ctx, ids[1])
				return if ok then nil else why or "Select one rectangle, ellipse, polygon or icon"
			end,
			run = function()
				local ids = ctx.selection()
				if #ids == 1 then
					convert(ctx, ids[1])
				end
			end,
		})
		add({
			section = "Edit",
			label = "Reverse path direction",
			icon = "swap",
			why = function(): string?
				if live_edit(ctx, sel_of(ctx)) then
					return nil
				end
				local id, t, why = one()
				return if id and t == "path" then nil else why or "Select one path"
			end,
			run = function()
				local eid = live_edit(ctx, sel_of(ctx))
				if eid and VE.active then
					VE.active.reverse()
					return
				end
				local id, t = one()
				if id and t == "path" then
					with_node(ctx, id, "Reverse path direction", function(nd)
						return reverse_op(nd, id)
					end)
				end
			end,
		})
		for _, rule in { { "evenodd", "Even-odd winding" }, { "nonzero", "Nonzero winding" } } do
			add({
				section = "Paint",
				label = rule[2],
				icon = "path",
				why = function(): string?
					local id, t, why = one()
					return if id and t == "path" then nil else why or "Select one path"
				end,
				run = function()
					local id, t = one()
					if not id or t ~= "path" then
						return
					end
					if VE.active and VE.active.editing_id() == id then
						VE.active.set_rule(rule[1])
					else
						ctx.edit({ { op = "vector", id = id, fillRule = rule[1] } }, "Winding")
					end
				end,
			})
		end
		for _, mode in { { true, "Fit viewBox to points" }, { false, "Fix viewBox" } } do
			add({
				section = "Edit",
				label = mode[2],
				icon = "frame",
				why = function(): string?
					local id, t, why = one()
					return if id and t == "path" then nil else why or "Select one path"
				end,
				run = function()
					local id, t = one()
					if not id or t ~= "path" then
						return
					end
					if VE.active and VE.active.editing_id() == id then
						VE.active.set_auto(mode[1])
						return
					end
					local bw, bh = box_of(ctx, id)
					with_node(ctx, id, mode[2], function(nd)
						return viewbox_op(nd, id, mode[1], bw, bh)
					end)
				end,
			})
		end
	end,
	-- Keys in the vector mode before other lanes' (the canvas has them too).
	key = function(_ctx: any, k: any): boolean
		local ctl = VE.active
		if ctl and ctl.active() then
			return ctl.key(k, nil)
		end
		return false
	end,
	-- (tests)
	_viewbox_op = viewbox_op,
	_convert_op = convert_op,
	_reverse_op = reverse_op,
	_icon_op = icon_op,
}
