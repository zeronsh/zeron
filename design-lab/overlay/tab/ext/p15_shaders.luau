--!nonstrict
local SavedNames = require("../../engine/saved_names")
-- Lane 15: project GLSL shaders in the inspector (reports/15.md).
-- A Shader section for one selected layer: its shader fills and effects
-- with controls generated from the uniforms' annotations (slider, number,
-- toggle, colour, vector, texture input), import of a .glsl file, the
-- shaders already in this file, gallery suggestions, fill/effect
-- conversion, an explicit still time and a source editor that recompiles
-- as you type. Every change is one ctx.source.edit call: one undo step.
local ui = require("../pointer").ui
local Kit = require("../kit")
local Look = require("../look")

local M = { id = "15-shaders" }

local TEMPLATE = [[/** @resolution */
uniform vec2 u_resolution;
/** @time */
uniform float u_time;

/**
 * @label Color
 * @color
 * @default #6c5ce7
 */
uniform vec3 u_color;

/**
 * @label Speed
 * @default 0.4
 * @range 0, 2
 */
uniform float u_speed;

void main() {
  vec2 uv = gl_FragCoord.xy / u_resolution;
  float wave = 0.5 + 0.5 * sin(uv.x * 6.2831 + u_time * u_speed * 3.0);
  gl_FragColor = vec4(mix(u_color * 0.35, u_color, wave * uv.y), 1.0);
}
]]

local lib
local function service(): any
	if not lib then
		lib = require("../../zeron")("design-lab")
	end
	return lib.service()
end

local function call(name: string, args: any, ok: (any) -> (), fail: ((any) -> ())?)
	local good, err = pcall(function()
		service():call(name, args, { timeout = 30 }):after(ok, fail or function() end)
	end)
	if not good and fail then
		fail(err)
	end
end

-- A plain, unfrozen copy of a reply or of document data: strings, numbers,
-- booleans and tables only. JSON null (userdata) and anything else is left
-- out, so nothing a service returns reaches ui state or an edit as is.
local function copy(v: any, depth: number?): any
	local t = type(v)
	if t == "string" or t == "number" or t == "boolean" then return v end
	if t ~= "table" then return nil end
	local d = depth or 0
	if d > 64 then return nil end
	local out = {}
	for k, x in v do
		local kt = type(k)
		if kt == "string" or kt == "number" then
			out[k] = copy(x, d + 1)
		end
	end
	return out
end
local plain = copy

local function list(v: any): { any }
	if type(v) ~= "table" then return {} end
	if v[1] == nil and next(v) ~= nil then return { v } end
	return v
end

local function message(e: any): string
	local s = if type(e) == "table" then (e.message or e.error or "failed") else tostring(e)
	s = string.gsub(tostring(s), "^[%w_]+: ", "")
	return string.sub(s, 1, 160)
end

local function name_of(layer: any): string
	if layer.title then return layer.title end
	local p = layer.path
	local n = if type(p) == "string" then string.match(p, "([^/]+)%.glsl$") else nil
	return n or (if layer.library then string.match(layer.library, "[^/]+$") else "Shader")
end

-- The live id the board streams for a custom paint (the scene's), for a
-- still at an explicit time: the root item, its paint and capture roles.
local function scene_paint(source: any, nodeId: string, layer: any): (any, any, any)
	local roots = source.roots
	local all = if roots and roots.peek then roots:peek() else nil
	local want = if layer.where == "effect" then nodeId .. "~fx" else nodeId
	-- (an effect layer's output holds the whole stack: "custom/<k1>+<k2>")
	local needle = if layer.where == "effect" then "custom/" else "custom/" .. (layer.key or "?") .. "\n"
	for _, root in all or {} do
		for _, it in root.nodes or {} do
			if it.id == want then
				for _, p in it.fill or {} do
					if type(p.live) == "string" and string.find(p.live, needle, 1, true) then
						return root, it, p
					end
				end
			end
		end
	end
	return nil
end

-- A still of a custom layer at `time`, stored and swapped in (one edit).
local function update_still(ctx: any, nodeId: string, info: any, layer: any, time: number, quiet: boolean?, done: (() -> ())?)
	local root, _it, paint = scene_paint(ctx.source, nodeId, layer)
	local function fail(why: string)
		if not quiet then ctx.toast("Could not update the still", why, "danger") end
		if done then done() end
	end
	if not paint then return fail("Show the layer on the board first") end
	local id = string.gsub(paint.live, "^filter/[^/]+/", "")
	local base, json = string.match(id, "^([^\n]+)\n[^\n]*\n(.+)$")
	if not base then return fail("This shader has no live preview") end
	local function ask(inputs: any?, text: boolean?)
		local args = { id = base, uniforms = json, time = time, still = true, wait = 8 }
		if inputs then
			args.inputId = tostring(os.time()) .. "-" .. tostring(math.random(1000000000))
			args.inputs = inputs
			args.text = text
		end
		call("live_frame", args, function(r: any)
			if type(r) ~= "table" or type(r.base64) ~= "string" or r.base64 == "" then
				return fail(if type(r) == "table" and r.error then message(r.detail or r.error) else "No still from the renderer")
			end
			call("shader_still", { did = ctx.source.did, key = layer.key, base64 = r.base64, id = id }, function(s: any)
				if layer.where == "effect" then
					-- (the stack's still sits on its first shader effect)
					local fx = copy(list(info.effect))
					for _, e in fx do
						if type(e) == "table" and e.type == "shader" and e.enabled ~= false and e.labKey then
							e.labStill = s.url
							e.labTime = time
							ctx.source.edit({ { op = "update", id = nodeId, props = { effect = fx } } }, "Shader still",
								{ join = quiet, done = done })
							return
						end
					end
					if done then done() end
					return
				end
				local items = copy(list(info.fill))
				local p = items[layer.index]
				if not p then
					if done then done() end
					return
				end
				p.url = s.url
				p[SavedNames.KEY] = p[SavedNames.KEY] or {}
				p[SavedNames.KEY].as = s.url
				p[SavedNames.KEY].labTime = time
				ctx.source.edit({ { op = "update", id = nodeId, props = { fill = items } } }, "Shader still", { join = quiet, done = done })
			end, function(e: any) fail(message(e)) end)
		end, function(e: any) fail(message(e)) end)
	end
	if paint.labInputs then
		local src = { root = root, roles = paint.labInputs }
		require("../shader_input")(ui, src, function(png: string?)
			if not png or not src.pngs then return fail("Cannot sample this layer") end
			ask(src.pngs, paint.labInputs.text == true)
		end)
	else
		ask(nil)
	end
end

-- ── the source editor ────────────────────────────────────────────────────

local function editor(ctx: any, open: any, state: any)
	local L = ctx.L
	local text = ui.use_state(state.source or "")
	local diags = ui.use_state({} :: { any })
	local status = ui.use_state("")
	local preview = ui.use_state(nil :: any)
	local live = ui.use_state(false)
	local pending = 0
	local applied_key = state.key

	local function apply(key: string, close: boolean, join: boolean)
		if key ~= applied_key or close then
			applied_key = key
			state.apply(key, join, if close then function() open:set(false) end else nil)
		end
	end

	local function check(close: boolean?)
		pending += 1
		local mine = pending
		local src = text:peek()
		call("shader_store", { source = src, name = state.path }, function(r: any)
			if mine ~= pending then return end
			if r.errors and #r.errors > 0 then
				diags:set(plain(r.errors) or {})
				status:set("Fix the errors to compile")
				return
			end
			local key = r.key
			status:set("Compiling")
			local size = string.format('{"@h":%d,"@w":%d}', math.floor(state.h or 432), math.floor(state.w or 768))
			call("live_frame", { id = "custom/" .. key, uniforms = size, compile = true, time = 0, wait = 8 }, function(f: any)
				if mine ~= pending then return end
				if type(f) == "table" and type(f.base64) == "string" and f.base64 ~= "" then
					diags:set({})
					status:set("Compiled")
					ui.decode_image(f.base64):after(function(b: any)
						if mine == pending then preview:set(b) end
					end, function() end)
					if close or live:peek() then
						apply(key, close == true, not close)
					end
				elseif type(f) == "table" and f.kind == "unavailable" then
					-- (no renderer: declarations checked, the board compiles it later)
					diags:set({})
					status:set("Start the local renderer to compile and preview")
					if close then apply(key, true, false) end
				else
					diags:set(if type(f) == "table" and type(f.diagnostics) == "table" and #f.diagnostics > 0
						then plain(f.diagnostics) else { { line = 0, message = message(if type(f) == "table" then (f.detail or f.error) else "failed") } })
					status:set("Does not compile")
				end
			end, function(e: any)
				if mine == pending then
					status:set(message(e))
				end
			end)
		end, function(e: any)
			if mine == pending then status:set(message(e)) end
		end)
	end
	local timer = 0
	local function changed(t: string)
		text:set(t)
		timer += 1
		local mine = timer
		ui.after(400, function()
			if mine == timer then check(false) end
		end)
	end
	ui.after(0, function() check(false) end)

	return ui.column {
		id = "shader-editor",
		w = 720, h = 520, gap = 10, p = 14, bg = L.card, rounded = 14, border = 1, border_color = L.rim,
		font = Look.UI,
		ui.row {
			w_full = true, items = "center", gap = 8,
			Kit.icon("code", 14),
			ui.text { state.title or "Shader source", text_size = 13, weight = 600, color = L.fg_strong, grow = 1, truncate = true, min_w = 0 },
			ui.text { function() return status:get() end, text_size = 12, color = L.pre, truncate = true },
			Kit.icon_btn(L, { icon = "x", label = "Close", on_click = function() open:set(false) end }),
		},
		ui.row {
			w_full = true, grow = 1, min_h = 0, gap = 10,
			ui.textarea {
				id = "shader-source",
				label = "Shader source",
				value = function(): string return text:get() end,
				on_change = changed,
				grow = 1, min_w = 0, h_full = true, p = 10, rounded = 8, border = 0,
				bg = L.field, focus = { outline = 1, outline_color = L.accent }, color = L.fg,
				text_size = 12, font = Look.FIELD,
			},
			ui.column {
				w = 200, shrink = 0, gap = 8, h_full = true,
				ui.div {
					w = 200, h = 112, rounded = 8, overflow = "hidden", bg = L.field,
					ui.presence(function() return preview:get() or "none" end, function(b: any)
						if b ~= "none" then
							return ui.image { src = b, w = 200, h = 112, fit = "cover" }
						end
						return ui.div { w = 200, h = 112, items = "center", justify = "center", color = L.faint, Kit.icon("image", 16) }
					end, { w = 200, h = 112 }),
				},
				ui.scroll {
					id = "shader-diagnostics", w_full = true, grow = 1, min_h = 0, gap = 4,
					ui.presence(function() return diags:get() end, function(list2: any)
						local col: any = { w_full = true, gap = 6 }
						for _, d in list2 or {} do
							table.insert(col, ui.column {
								w_full = true, gap = 2, p = 6, rounded = 6, bg = L.field,
								ui.text { if (d.line or 0) > 0 then `Line {d.line}` else "Shader", text_size = 11, weight = 600, color = L.danger },
								ui.text { d.message or "", text_size = 12, color = L.fg, wrap = true, w_full = true, literal = true },
							})
						end
						return ui.column(col)
					end, { w_full = true }),
				},
				Kit.check(L, { id = "shader-live", label = "Apply as you type", get = function() return live:get() end,
					set = function(on: boolean) live:set(on); if on then check(false) end end }),
				ui.row {
					w_full = true, gap = 6,
					Kit.button(L, { id = "shader-cancel", label = "Close", grow = 1, on_click = function() open:set(false) end }),
					Kit.button(L, { id = "shader-apply", label = "Apply", kind = "primary", grow = 1, on_click = function() check(true) end }),
				},
			},
		},
	}
end

-- ── controls ─────────────────────────────────────────────────────────────

local function fmt(x: number): string
	local r = math.floor(x * 1000 + 0.5) / 1000
	return if r == math.floor(r) then tostring(math.floor(r)) else tostring(r)
end

local function hex(v: any, alpha: boolean?): string
	if type(v) == "string" then return v end
	if type(v) == "table" then
		local out = "#"
		for i = 1, (if alpha then 4 else 3) do
			out ..= string.format("%02x", math.floor(math.clamp(tonumber(v[i]) or (if i == 4 then 1 else 0), 0, 1) * 255 + 0.5))
		end
		return out
	end
	return if alpha then "#ffffffff" else "#ffffff"
end

local function label_row(L: any, label: string, control: any): any
	return ui.row {
		w_full = true, h = 28, gap = 6, items = "center",
		ui.text { label, text_size = 12, color = L.pre, w = 72, shrink = 0, truncate = true },
		ui.div { grow = 1, min_w = 0, control },
	}
end

local function control(ctx: any, u: any, value: any, set: (v: any, join: boolean?) -> (), pictures: { any }, library: boolean): any?
	local L = ctx.L
	local label = u.label or u.name
	if u.kind == "resolution" or u.kind == "time" or u.kind == "mouse" then
		return nil
	end
	if u.kind == "float" or u.kind == "int" then
		local n = if type(value) == "number" then value else (tonumber(u.default) or 0)
		local shown = ui.use_state(n)
		local num = Kit.num(L, {
			id = "shader-u-" .. u.name, tip = label, get = function() return shown:get() end,
			min = u.min, max = u.max, step = if u.kind == "int" then 1 else (if u.min and u.max then (u.max - u.min) / 100 else 0.01),
			set = function(x: number)
				if u.kind == "int" then x = math.floor(x + 0.5) end
				shown:set(x)
				set(x)
			end,
		})
		if u.min and u.max and u.max > u.min then
			local seq = 0
			return ui.column {
				w_full = true, gap = 2,
				label_row(L, label, ui.div { w = 72, num }),
				ui.slider {
					id = "shader-slider-" .. u.name, label = label, w_full = true,
					min = u.min, max = u.max, step = if u.kind == "int" then 1 else (u.max - u.min) / 200,
					value = function() return shown:get() end,
					value_text = function() return fmt(shown:get()) end,
					on_change = function(x: number)
						if u.kind == "int" then x = math.floor(x + 0.5) end
						shown:set(x)
						seq += 1
						local mine = seq
						-- (a drag commits at rest: one undo step, fewer programs)
						ui.after(if library then 220 else 90, function()
							if mine == seq then set(x, true) end
						end)
					end,
				},
			}
		end
		return label_row(L, label, num)
	elseif u.kind == "bool" then
		local on = value == true or value == 1 or (value == nil and u.default == true)
		return Kit.check(L, { id = "shader-u-" .. u.name, label = label, get = function() return on end, set = function(x: boolean) set(x) end })
	elseif u.kind == "color" then
		local current = ui.use_state(hex(value or u.default, u.alpha))
		return label_row(L, label, Kit.field(L, {
			id = "shader-u-" .. u.name, tip = label, mono = true,
			leading = Kit.swatch(L, function() return current:get() end),
			value = function() return current:get() end,
			commit = function(t: string)
				local h = string.lower((string.gsub(t, "%s", "")))
				if string.sub(h, 1, 1) ~= "#" then h = "#" .. h end
				if #h == 4 then h = "#" .. string.rep(string.sub(h, 2, 2), 2) .. string.rep(string.sub(h, 3, 3), 2) .. string.rep(string.sub(h, 4, 4), 2) end
				if string.match(h, "^#%x+$") and (#h == 7 or (#h == 9 and u.alpha)) then
					current:set(h)
					set(h)
				else
					ctx.toast("Use a hex colour", "For example #6c5ce7", "danger")
				end
			end,
		}))
	elseif u.kind == "vec" then
		local v = if type(value) == "table" then copy(value) else copy(u.default) or {}
		local row: any = { w_full = true, gap = 4 }
		local axes = { "X", "Y", "Z", "W" }
		for i = 1, u.dims or 2 do
			table.insert(row, ui.div { grow = 1, basis = 0, min_w = 0, Kit.num(L, {
				id = `shader-u-{u.name}-{i}`, label = axes[i], tip = `{label} {axes[i]}`,
				get = function() return tonumber(v[i]) or 0 end,
				set = function(x: number)
					v[i] = if u.integer then math.floor(x + 0.5) else x
					set(copy(v))
				end,
			}) })
		end
		return ui.column { w_full = true, gap = 2, ui.text { label, text_size = 12, color = L.pre, truncate = true }, ui.row(row) }
	elseif u.kind == "sampler" or u.kind == "sdf" then
		if u.kind == "sdf" or u.fixed or library then
			local what = if u.kind == "sdf" then "Shape distance" elseif u.default == (SavedNames.SAMPLER_PREFIX .. "background") then "Background" else "Layer content"
			return label_row(L, label, ui.row {
				h = 24, px = 8, rounded = 6, bg = L.field, items = "center", gap = 6,
				Kit.icon(if u.kind == "sdf" then "target" else "layers", 12, L.pre),
				ui.text { what, text_size = 12, color = L.val, truncate = true },
			})
		end
		local current = if type(value) == "string" and value ~= "" then value else (u.default or "none")
		local open = ui.use_state(false)
		local function title(): string
			if current == (SavedNames.SAMPLER_PREFIX .. "object") then return "Fills below" end
			if current == (SavedNames.SAMPLER_PREFIX .. "background") then return "Background" end
			if current == "none" then return "None" end
			for _, p in pictures do
				if p.url == current then return p.name end
			end
			return "Missing picture"
		end
		local mp: any = {
			open = open, label = label,
			anchor = ui.button {
				id = "shader-u-" .. u.name, label = label, w_full = true, h = 28, pl = 4, pr = 8, gap = 6, rounded = 8, border = 0,
				bg = L.field, hover = { bg = L.field_active }, items = "center", on_click = ui.toggle(open),
				ui.div { w = 20, h = 20, rounded = 4, overflow = "hidden", bg = L.card, items = "center", justify = "center",
					(function()
						local key
						for _, p in pictures do
							if p.url == current then key = p.key end
						end
						local Draw = require("../draw")
						local bmp = key and Draw.images[key]
						if key and not bmp then pcall(Draw.want, key) end
						if bmp and type(bmp) ~= "string" then
							return ui.image { src = bmp, w = 20, h = 20, fit = "cover" }
						end
						return Kit.icon(if current == (SavedNames.SAMPLER_PREFIX .. "background") then "layers" elseif current == (SavedNames.SAMPLER_PREFIX .. "object") then "image" else "pImage", 12, L.pre)
					end)(),
				},
				ui.text { title(), text_size = 12, color = L.fg, grow = 1, truncate = true, min_w = 0 },
				ui.div { shrink = 0, color = L.faint, Kit.icon("chevDown", 13) },
			},
		}
		local function item(text: string, v: string)
			table.insert(mp, Kit.menu_item(L, { label = text, checked = current == v, on_click = function() set(v) end }))
		end
		item("Fills below", (SavedNames.SAMPLER_PREFIX .. "object"))
		item("Background", (SavedNames.SAMPLER_PREFIX .. "background"))
		if #pictures > 0 then
			table.insert(mp, Kit.menu_head(L, "Pictures"))
			for _, p in pictures do
				item(p.name, p.url)
			end
		end
		table.insert(mp, Kit.menu_sep(L))
		item("None", "none")
		for k, v in Kit.pop_style(L) do
			mp[k] = v
		end
		mp.w = 220
		return label_row(L, label, ui.menu(mp))
	end
	return nil
end

-- ── the section ──────────────────────────────────────────────────────────

local function panel(ctx: any, nodeId: string): any
	local L = ctx.L
	local info = ui.use_state(nil :: any)
	local rev = ui.use_state(0)
	local editing = ui.use_state(false)
	local edit_state = {}
	local menu_open = ui.use_state(false)
	local suggestions = ui.use_state({} :: { any })
	local alive = true

	-- Out-of-date stills (engine/lab_shader.luau `labStale`: no still yet, or
	-- one drawn for another look, size or turn) are drawn again, one layer a
	-- pass, joined to the change that made them stale. Each look is tried once.
	local tried: { [string]: boolean } = {}
	local checking = false
	local refresh: () -> ()
	local function refresh_stale()
		if checking or not alive then return end
		checking = true
		ui.after(900, function()
			checking = false
			local i = info:peek()
			if not alive or not i then return end
			local head = false
			for _, layer in i.layers or {} do
				if layer.key and layer.enabled ~= false and not (layer.where == "effect" and head) then
					head = head or layer.where == "effect"
					local _root, _it, paint = scene_paint(ctx.source, nodeId, layer)
					local look = if paint then string.gsub(paint.live, "^filter/[^/]+/", "") else nil
					if paint and paint.labStale and look and not tried[look] then
						tried[look] = true
						-- (then the next one, from the refreshed layer info)
						update_still(ctx, nodeId, i, layer, tonumber(layer.time) or 0, true, function()
							if alive then refresh() end
						end)
						return
					end
				end
			end
		end)
	end

	function refresh()
		call("shader_info", { did = ctx.source.did, id = nodeId }, function(r: any)
			if alive then
				info:set(plain(r))
				rev:set(rev:peek() + 1)
				refresh_stale()
				call("shader_suggest", { image = r.image }, function(s: any)
					if alive then suggestions:set(plain(type(s) == "table" and s.shaders) or {}) end
				end)
			end
		end, function() end)
	end
	refresh()
	local off
	pcall(function()
		off = service():on("changed", function(e: any)
			if type(e) == "table" and e.did == ctx.source.did then
				refresh()
			end
		end)
	end)
	ui.on_cleanup(function()
		alive = false
		if type(off) == "function" then off() end
	end)

	local function edit(props: any, label: string, join: boolean?, done: (() -> ())?)
		-- (the snapshot follows at once: a second change before the refresh
		-- builds on this one instead of the reply it came from)
		-- (a new value, never the stored one changed in place)
		local snap = info:peek()
		if snap then
			local nextInfo = table.clone(snap)
			if props.fill ~= nil then nextInfo.fill = copy(props.fill) end
			if props.effect ~= nil then nextInfo.effect = copy(props.effect) end
			info:set(nextInfo)
		end
		ctx.source.edit({ { op = "update", id = nodeId, props = props } }, label, { join = join, done = function(ok: boolean)
			refresh()
			if done then done() end
			local _ = ok
		end })
	end

	local function items_of(where: string): { any }
		local i = info:peek()
		return copy(list(if where == "fill" then i.fill else i.effect))
	end

	local function add_fill(fill: any, label: string, after: ((number) -> ())?)
		local fills = items_of("fill")
		table.insert(fills, fill)
		local index = #fills
		edit({ fill = fills }, label, false, function()
			if after then after(index) end
		end)
	end

	local function add_custom(key: string, path: string?, as: string, values: any?, then_edit: string?)
		local function opened()
			if then_edit then
				local i = info:peek()
				for _, layer in (i and i.layers) or {} do
					if layer.key == key and layer.where == as then
						edit_state.open_for(layer, then_edit)
						break
					end
				end
			end
		end
		if as == "effect" then
			local fx = items_of("effect")
			table.insert(fx, { type = "shader", url = path or "shaders/shader.glsl", uniforms = values, labKey = key })
			edit({ effect = fx }, "Add shader effect", false, opened)
		else
			local url = "lab:custom/" .. key
			add_fill({ type = "image", url = url, mode = "stretch",
				[SavedNames.KEY] = { as = url, shader = { type = "shader", url = path or "shaders/shader.glsl", uniforms = values } } },
				"Add shader fill", opened)
				-- (its still, for screenshots and exports, follows from refresh_stale)
		end
	end

	local function store(source: string, name: string?, as: string, then_edit: boolean?)
		call("shader_store", { source = source, name = name }, function(r: any)
			if r.errors and #r.errors > 0 then
				ctx.toast("This shader has errors", `Line {r.errors[1].line}: {r.errors[1].message}`, "danger")
				-- (open it anyway in the editor on a new paint later: nothing stored)
				return
			end
			add_custom(r.key, r.path, as, nil, if then_edit then source else nil)
		end, function(e: any)
			ctx.toast("Could not import the shader", message(e), "danger")
		end)
	end

	local function import(as: string)
		ui.open_files({ title = "Import a GLSL shader" }):after(function(files: any)
			local f = files and files[1]
			if not f then return end
			local name = if type(f) == "table" then (f.name or "") else ""
			if not string.match(string.lower(name), "%.glsl$") and not string.match(string.lower(name), "%.frag$") then
				ctx.toast("Choose a .glsl or .frag file", nil, "danger")
				return
			end
			ui.read_file(f):after(function(text: any)
				if type(text) ~= "string" or #text > 65536 then
					ctx.toast("Choose a shader under 64 KiB", nil, "danger")
					return
				end
				store(text, name, as, false)
			end, function(e: any)
				ctx.toast("Could not read the file", message(e), "danger")
			end)
		end, function() end)
	end
	edit_state.import = import

	-- The editor, for one layer.
	function edit_state.open_for(layer: any, source: string?)
		local function show(src: string)
			local i = info:peek()
			local b = i and i.box
			edit_state.current = {
				source = src, key = layer.key, path = layer.path, title = name_of(layer),
				w = 768, h = 432,
				apply = function(key: string, join: boolean, done: (() -> ())?)
					local where = layer.where
					local items = items_of(where)
					local p = items[layer.index]
					if not p then return end
					if where == "fill" then
						local url = "lab:custom/" .. key
						p.url = url
						p.mode = "stretch"
						p[SavedNames.KEY] = p[SavedNames.KEY] or {}
						p[SavedNames.KEY].as = url
						p[SavedNames.KEY].shader = p[SavedNames.KEY].shader or { type = "shader", url = layer.path or "shaders/shader.glsl" }
					else
						p.labKey = key
					end
					-- (the editor's own record; the layer row stays as the reply gave it)
					if edit_state.current then edit_state.current.key = key end
					edit({ [where] = items }, "Edit shader source", join, done)
				end,
			}
			local _ = b
			editing:set(true)
		end
		if source then return show(source) end
		call("shader_source", { key = layer.key, library = layer.library }, function(r: any)
			if r.source then show(r.source) else ctx.toast("Shader source unavailable", nil, "danger") end
		end)
	end

	-- A library fill becomes a project shader with the same values.
	local function to_custom(layer: any, then_where: string, done: ((key: string, path: string) -> ())?)
		call("shader_from_library", { id = layer.library }, function(r: any)
			if not r.key then
				ctx.toast("This library shader can't be edited", r.error, "danger")
				return
			end
			if done then done(r.key, r.path) end
			local _ = then_where
		end, function(e: any) ctx.toast("Could not copy the shader", message(e), "danger") end)
	end

	local function convert(layer: any)
		local fills, fx = items_of("fill"), items_of("effect")
		local function finish(key: string, path: string?, values: any)
			if layer.where == "fill" then
				table.remove(fills, layer.index)
				table.insert(fx, { type = "shader", url = path or "shaders/shader.glsl", uniforms = values, labKey = key })
				edit({ fill = fills, effect = fx }, "Shader fill to effect")
			else
				table.remove(fx, layer.index)
				local url = "lab:custom/" .. key
				table.insert(fills, { type = "image", url = url, mode = "stretch",
					[SavedNames.KEY] = { as = url, shader = { type = "shader", url = path or "shaders/shader.glsl", uniforms = values } } })
				edit({ fill = fills, effect = fx }, "Shader effect to fill")
			end
		end
		if layer.key then
			finish(layer.key, layer.path, copy(layer.values))
		elseif layer.library then
			to_custom(layer, "effect", function(key: string, path: string) finish(key, path, copy(layer.values)) end)
		end
	end

	local function remove(layer: any)
		local items = items_of(layer.where)
		table.remove(items, layer.index)
		edit({ [layer.where] = items }, if layer.where == "fill" then "Remove shader fill" else "Remove shader effect")
	end

	local function toggle(layer: any)
		local items = items_of(layer.where)
		local p = items[layer.index]
		if not p then return end
		p.enabled = if p.enabled == false then nil else false
		edit({ [layer.where] = items }, if p.enabled == false then "Hide shader" else "Show shader")
	end

	local function set_value(layer: any, name: string, v: any, join: boolean?)
		local items = items_of(layer.where)
		local p = items[layer.index]
		if not p then return end
		local s
		if layer.where == "fill" then
			p[SavedNames.KEY] = p[SavedNames.KEY] or {}
			p[SavedNames.KEY].shader = p[SavedNames.KEY].shader or { type = "shader" }
			s = p[SavedNames.KEY].shader
		else
			s = p
		end
		s.uniforms = if type(s.uniforms) == "table" then s.uniforms else {}
		s.uniforms[name] = v
		edit({ [layer.where] = items }, "Shader values", join)
	end

	local function layer_view(i: any, layer: any): any
		local rows: any = { w_full = true, gap = 6, pt = 6, id = `shader-layer-{layer.where}-{layer.index}` }
		table.insert(rows, ui.row {
			w_full = true, h = 28, gap = 4, items = "center",
			ui.div { shrink = 0, color = if layer.enabled then L.fg else L.faint, Kit.icon("sparkles", 13) },
			ui.text { name_of(layer), text_size = 12, weight = 500, color = L.fg_strong, grow = 1, truncate = true, min_w = 0,
				opacity = if layer.enabled then 1 else 0.5 },
			ui.row { shrink = 0, h = 20, px = 6, rounded = 6, bg = L.field, items = "center",
				ui.text { if layer.where == "fill" then "Fill" else "Effect", text_size = 11, color = L.pre } },
			Kit.icon_btn(L, { icon = "code", label = if layer.library then "Edit a copy of the source" else "Edit source", size = 24,
				id = `shader-edit-{layer.where}-{layer.index}`,
				on_click = function()
					if layer.library then
						to_custom(layer, "fill", function(key: string, path: string)
							local items = items_of("fill")
							local p = items[layer.index]
							local url = "lab:custom/" .. key
							p.url, p.mode = url, "stretch"
							p[SavedNames.KEY] = p[SavedNames.KEY] or {}
							p[SavedNames.KEY].as = url
							p[SavedNames.KEY].shader = p[SavedNames.KEY].shader or {}
							p[SavedNames.KEY].shader.type, p[SavedNames.KEY].shader.url = "shader", path
							edit({ fill = items }, "Edit shader source", false, function()
								edit_state.open_for({ where = "fill", index = layer.index, key = key, path = path, values = layer.values, title = layer.title })
							end)
						end)
					else
						edit_state.open_for(layer)
					end
				end }),
			Kit.icon_btn(L, { icon = "swap", label = if layer.where == "fill" then "Make it an effect" else "Make it a fill", size = 24,
				id = `shader-convert-{layer.where}-{layer.index}`, on_click = function() convert(layer) end }),
			Kit.icon_btn(L, { icon = if layer.enabled then "eye" else "eyeOff", label = if layer.enabled then "Hide shader" else "Show shader", size = 24,
				id = `shader-toggle-{layer.where}-{layer.index}`, on_click = function() toggle(layer) end }),
			Kit.icon_btn(L, { icon = "minus", label = "Remove shader", size = 24,
				id = `shader-remove-{layer.where}-{layer.index}`, on_click = function() remove(layer) end }),
		})
		if layer.missing then
			table.insert(rows, ui.text { "Source missing from this workspace", text_size = 12, color = L.danger, truncate = true })
		end
		for _, e in layer.errors or {} do
			table.insert(rows, ui.text { if (e.line or 0) > 0 then `Line {e.line}: {e.message}` else e.message, text_size = 12,
				color = L.danger, wrap = true, w_full = true, literal = true })
			break
		end
		for _, u in layer.uniforms or {} do
			local c = control(ctx, u, layer.values[u.name], function(v: any, join: boolean?)
				set_value(layer, u.name, v, join)
			end, i.pictures or {}, layer.library ~= nil)
			if c then table.insert(rows, c) end
		end
		if layer.key and (layer.where == "fill" or layer.head) then
			local t = ui.use_state(tonumber(layer.time) or 0)
			local tag = if layer.where == "fill" then tostring(layer.index) else `fx-{layer.index}`
			table.insert(rows, ui.row {
				w_full = true, gap = 6, items = "center",
				ui.div { w = 96, shrink = 0, Kit.num(L, { id = `shader-time-{tag}`, icon = "clock", tip = "Still time in seconds",
					unit = "s", min = 0, max = 86400, step = 0.1, get = function() return t:get() end, set = function(x: number) t:set(x) end }) },
				ui.div { grow = 1, min_w = 0, Kit.button(L, { id = `shader-still-{tag}`, label = "Update still", icon = "image", w = "100%",
					on_click = function() update_still(ctx, nodeId, i, layer, t:peek()) end }) },
			})
		end
		return ui.column(rows)
	end

	local function add_menu(i: any): any
		local mp: any = {
			open = menu_open, label = "Add shader",
			anchor = Kit.icon_btn(L, { icon = "plus", label = "Add shader", id = "shader-add", size = 24, on_click = ui.toggle(menu_open) }),
		}
		local function row(text: string, fn: () -> ())
			table.insert(mp, Kit.menu_item(L, { label = text, on_click = function()
				menu_open:set(false)
				fn()
			end }))
		end
		row("Import GLSL file", function() import("fill") end)
		if i and i.kind ~= "text" then
			row("Import GLSL file as effect", function() import("effect") end)
		end
		row("New shader", function() store(TEMPLATE, "shader", "fill", true) end)
		local used = (i and i.used) or {}
		if #used > 0 then
			table.insert(mp, Kit.menu_head(L, "In this file"))
			for k, s in used do
				if k > 8 then break end
				row(s.name, function()
					if s.kind == "custom" then
						add_custom(s.id, s.path, "fill")
					else
						call("shader_library_fill", { id = s.id }, function(r: any) add_fill(r.fill, "Add shader fill") end,
							function(e: any) ctx.toast("Could not add the shader", message(e), "danger") end)
					end
				end)
			end
		end
		local sug = suggestions:peek()
		if #sug > 0 then
			table.insert(mp, Kit.menu_head(L, if i and i.image then "Picture filters" else "Gallery"))
			for k, s in sug do
				if k > 6 then break end
				row(s.title, function()
					call("shader_library_fill", { id = s.id }, function(r: any) add_fill(r.fill, "Add shader fill") end,
						function(e: any) ctx.toast("Could not add the shader", message(e), "danger") end)
				end)
			end
		end
		for k, v in Kit.pop_style(L) do
			mp[k] = v
		end
		mp.w = 230
		return ui.menu(mp)
	end

	return ui.column {
		id = "shader-panel", w_full = true,
		ui.presence(function() return rev:get() end, function()
			local i = info:peek()
			local body: { any } = {}
			for _, layer in (i and i.layers) or {} do
				table.insert(body, layer_view(i, layer))
			end
			return Kit.section(L, "Shader", { add_menu(i) }, body)
		end, { w_full = true }),
		ui.modal {
			open = editing, label = "Shader source", dismiss_on_backdrop = false,
			build = function()
				return ui.component(function()
					return editor(ctx, editing, edit_state.current or {})
				end)({})
			end,
		},
	}
end

-- The section, for one selected layer.
function M.inspector(ctx: any, ids: { string }): any
	if #ids ~= 1 or not ctx.source or not ctx.source.did then
		return nil
	end
	return ui.component(function()
		return panel(ctx, ids[1])
	end)({})
end

-- Keyboard access: everything in the section is in the palette too.
function M.actions(ctx: any, add: (any) -> ())
	local function one(): string?
		local ids = ctx.selection()
		return if #ids == 1 then ids[1] else nil
	end
	local function why(): string?
		return if one() == nil then "Select one layer" else nil
	end
	local function with_info(fn: (string, any) -> ())
		local id = one()
		if not id then return end
		call("shader_info", { did = ctx.source.did, id = id }, function(r: any) fn(id, plain(r) or {}) end,
			function(e: any) ctx.toast("Shader", message(e), "danger") end)
	end
	local function store_then(id: string, source: string, name: string?, as: string, info: any)
		call("shader_store", { source = source, name = name }, function(r: any)
			if r.errors and #r.errors > 0 then
				ctx.toast("This shader has errors", `Line {r.errors[1].line}: {r.errors[1].message}`, "danger")
				return
			end
			local props
			if as == "effect" then
				local fx = copy(list(info.effect))
				table.insert(fx, { type = "shader", url = r.path, labKey = r.key })
				props = { effect = fx }
			else
				local fills = copy(list(info.fill))
				local url = "lab:custom/" .. r.key
				table.insert(fills, { type = "image", url = url, mode = "stretch", [SavedNames.KEY] = { as = url, shader = { type = "shader", url = r.path } } })
				props = { fill = fills }
			end
			ctx.source.edit({ { op = "update", id = id, props = props } }, if as == "effect" then "Add shader effect" else "Add shader fill")
		end, function(e: any) ctx.toast("Could not add the shader", message(e), "danger") end)
	end
	local function import(as: string)
		with_info(function(id: string, info: any)
			ui.open_files({ title = "Import a GLSL shader" }):after(function(files: any)
				local f = files and files[1]
				if not f then return end
				ui.read_file(f):after(function(text: any)
					if type(text) ~= "string" or #text > 65536 then
						ctx.toast("Choose a shader under 64 KiB", nil, "danger")
						return
					end
					store_then(id, text, if type(f) == "table" then f.name else nil, as, info)
				end, function(e: any) ctx.toast("Could not read the file", message(e), "danger") end)
			end, function() end)
		end)
	end
	add({ section = "Paint", label = "Import GLSL shader as fill", icon = "code", why = why, run = function() import("fill") end })
	add({ section = "Paint", label = "Import GLSL shader as effect", icon = "code", why = why, run = function() import("effect") end })
	add({ section = "Paint", label = "Add new shader fill", icon = "sparkles", why = why, run = function()
		with_info(function(id: string, info: any) store_then(id, TEMPLATE, "shader", "fill", info) end)
	end })
	add({ section = "Paint", label = "Update shader stills", icon = "image", why = why, run = function()
		with_info(function(id: string, info: any)
			local n = 0
			for _, layer in info.layers or {} do
				if layer.key and (layer.where == "fill" or layer.head) then
					n += 1
					update_still(ctx, id, info, layer, tonumber(layer.time) or 0)
					break
				end
			end
			if n == 0 then ctx.toast("No project shader on this layer") end
		end)
	end })
end

return M
