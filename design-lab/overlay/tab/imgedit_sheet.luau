--!nonstrict
-- The image editor beside Properties (lane 18): remove or replace the
-- background with a brushable mask, or trace into vectors, previewed
-- against the original before anything in the design changes. Applies to
-- every selected image layer as a batch; each layer is one undo step.
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")
local Draw = require("./draw")
local zeron = require("../zeron")("design-lab")

local M = {}

M.OPS = {
	cutout = { title = "Remove background", icon = "sparkles" },
	replace = { title = "Replace background", icon = "swap" },
	vectorize = { title = "Vectorize", icon = "pen" },
}

local open_st = nil
-- The open editor's op ("" when closed), one per window.
function M.open_state(): any
	if not open_st then
		open_st = ui.state("design-lab.imgedit.open", "")
	end
	return open_st
end

local W, H = 396, 268

local function service()
	return zeron.service()
end

-- Path data (M L C Z, absolute) into a ui.path, scaled.
local function to_path(d: string, k: number, ox: number, oy: number): any
	local p = ui.path()
	local t = {}
	for tok in string.gmatch(d, "%S+") do
		t[#t + 1] = tok
	end
	local i = 1
	while i <= #t do
		local op = t[i]
		if op == "M" then
			p = p:move(ox + tonumber(t[i + 1]) * k, oy + tonumber(t[i + 2]) * k)
			i += 3
		elseif op == "L" then
			p = p:line(ox + tonumber(t[i + 1]) * k, oy + tonumber(t[i + 2]) * k)
			i += 3
		elseif op == "C" then
			p = p:cubic(ox + tonumber(t[i + 1]) * k, oy + tonumber(t[i + 2]) * k, ox + tonumber(t[i + 3]) * k,
				oy + tonumber(t[i + 4]) * k, ox + tonumber(t[i + 5]) * k, oy + tonumber(t[i + 6]) * k)
			i += 7
		elseif op == "Z" then
			p = p:close()
			i += 1
		else
			i += 1
		end
	end
	return p
end
M.to_path = to_path

local function defaults(op: string): any
	if op == "vectorize" then
		return { colors = 6, detail = 6, smooth = 5, background = "auto", placement = "replace" }
	end
	local p = { tolerance = 25, feather = 1, edge = 0, contiguous = true, decontaminate = true }
	if op == "replace" then
		p.provider = "color"
		p.color = "#f4f4f5"
		p.prompt = ""
	end
	return p
end
M.defaults = defaults

-- props: { ctx, did, op, ids, info (imgedit_info reply), on_jobs(jobs), close }
function M.Sheet(props: any): Node
	return ui.component(function(): Node
		local ctx, L = props.ctx, props.ctx.L
		local op = props.op
		local spec = M.OPS[op]
		local ids = props.ids
		local info = props.info or {}
		local first = nil
		for _, l in info.layers or {} do
			if l.key and l.editable then
				first = l
				break
			end
		end
		local params = ui.use_state(defaults(op))
		local strokes = ui.use_state({})
		local live = ui.use_state(nil :: any) -- the stroke being drawn
		local brush = ui.use_state("off")
		local size = ui.use_state(24)
		local view = ui.use_state("result")
		local preview = ui.use_state(nil :: any)
		local busy = ui.use_state(false)
		local err = ui.use_state("")
		local pics = ui.use_state(0)
		local serial = 0

		local function want(key: string?)
			if key and Draw.images[key] == nil then
				Draw.ensure({ key }, function()
					pics:set(pics:peek() + 1)
				end)
			end
		end
		if first then
			want(first.key)
		end

		local function full_params(): any
			local p = table.clone(params:peek())
			if op ~= "vectorize" then
				p.strokes = strokes:peek()
			end
			return p
		end

		local function refresh()
			if not first then
				return
			end
			serial += 1
			local mine = serial
			ui.after(220, function()
				if mine ~= serial then
					return
				end
				busy:set(true)
				service():call("imgedit_preview", { did = props.did, layer = first.id, op = op, params = full_params() }, { timeout = 120 })
					:after(function(r: any)
						if mine ~= serial then
							return
						end
						busy:set(false)
						if type(r) ~= "table" or r.error then
							err:set(if type(r) == "table" then tostring(r.error) else "Preview failed")
							return
						end
						err:set("")
						preview:set(r)
						if r.key then
							want(r.key)
						end
					end, function(e: any)
						busy:set(false)
						err:set(tostring(e))
					end)
			end)
		end
		ui.effect(function()
			local _ = params:get()
			local _s = strokes:get()
			refresh()
		end)

		local function set(k: string, v: any)
			local p = table.clone(params:peek())
			p[k] = v
			params:set(p)
		end

		-- picture placement inside the preview box
		local function fit(): (number, number, number)
			local iw = (first and first.w) or (preview:peek() and preview:peek().w) or W
			local ih = (first and first.h) or (preview:peek() and preview:peek().h) or H
			local k = math.min((W - 16) / iw, (H - 16) / ih)
			return k, (W - iw * k) / 2, (H - ih * k) / 2
		end

		local function to_image(x: number, y: number): (number, number)
			local k, ox, oy = fit()
			local iw = (first and first.w) or W
			local ih = (first and first.h) or H
			return (x - ox) / k / iw, (y - oy) / k / ih
		end

		local function draw(c: any)
			local _ = pics:get()
			local pv = preview:get()
			local which = view:get()
			local st = strokes:get()
			local cur = live:get()
			c:rect(0, 0, W, H, L.field, 10)
			local k, ox, oy = fit()
			local iw = (first and first.w) or W
			local ih = (first and first.h) or H
			local dw, dh = iw * k, ih * k
			-- checkerboard under transparency
			local cell = 8
			for yy = 0, math.ceil(dh / cell) - 1 do
				for xx = 0, math.ceil(dw / cell) - 1 do
					if (xx + yy) % 2 == 0 then
						c:rect(ox + xx * cell, oy + yy * cell, math.min(cell, dw - xx * cell), math.min(cell, dh - yy * cell), L.hover)
					end
				end
			end
			local function bitmap(key: string?)
				local b = key and Draw.images[key]
				if b then
					pcall(c.image, c, b, ox, oy, dw, dh, { fit = "fill" })
					return true
				end
				return false
			end
			if which == "original" or not pv then
				bitmap(first and first.key)
			elseif op == "vectorize" then
				local s = dw / pv.w
				for _, ly in pv.layers or {} do
					pcall(function()
						c:fill(to_path(ly.d, s, ox, oy), ly.color, "evenodd")
					end)
				end
			elseif not bitmap(pv.key) then
				bitmap(first and first.key)
			end
			if op ~= "vectorize" and which ~= "original" then
				local list = table.clone(st)
				if cur then
					table.insert(list, cur)
				end
				for _, s in list do
					local pts = s.pts
					if #pts >= 2 then
						local path = ui.path():move(ox + pts[1] * dw, oy + pts[2] * dh)
						if #pts == 2 then
							path = path:line(ox + pts[1] * dw + 0.01, oy + pts[2] * dh)
						end
						for i = 3, #pts - 1, 2 do
							path = path:line(ox + pts[i] * dw, oy + pts[i + 1] * dh)
						end
						local color = if s.mode == "erase" then "#ef444466" else "#22c55e66"
						pcall(c.stroke, c, path, color, math.max(2, s.r * 2 * k), { cap = "round", join = "round" })
					end
				end
			end
		end

		local function press(e: any)
			local mode = brush:peek()
			if mode == "off" or op == "vectorize" or not first then
				return
			end
			local x, y = to_image(e.local_x, e.local_y)
			live:set({ mode = mode, r = size:peek(), pts = { x, y } })
			view:set("result")
		end
		local function move(e: any)
			local cur = live:peek()
			if not cur then
				return
			end
			local x, y = to_image(e.local_x, e.local_y)
			local pts = cur.pts
			local lx, ly = pts[#pts - 1], pts[#pts]
			local iw = first.w or W
			if math.abs(x - lx) * iw + math.abs(y - ly) * (first.h or H) < math.max(2, cur.r * 0.25) then
				return
			end
			local nxt = table.clone(pts)
			nxt[#nxt + 1] = x
			nxt[#nxt + 1] = y
			if #nxt > 4000 then
				return
			end
			live:set({ mode = cur.mode, r = cur.r, pts = nxt })
		end
		local function release(_e: any)
			local cur = live:peek()
			if not cur then
				return
			end
			live:set(nil)
			local list = table.clone(strokes:peek())
			table.insert(list, cur)
			strokes:set(list)
		end

		local function apply()
			if not first then
				return
			end
			local p = full_params()
			local function go()
				service():call("imgedit_apply", { did = props.did, ids = ids, op = op, params = p }):after(function(r: any)
					local jobs = if type(r) == "table" then r.jobs else nil
					local bad = nil
					for _, j in jobs or {} do
						if j.error then
							bad = j.error
						end
					end
					if bad then
						ctx.toast(`{spec.title} didn't start`, bad, "danger")
					end
					if props.on_jobs then
						props.on_jobs(jobs or {})
					end
					service():call("imgedit_drop_preview", { did = props.did, layer = first.id })
					props.close()
				end, function(e: any)
					ctx.toast(`{spec.title} didn't start`, tostring(e), "danger")
				end)
			end
			if op == "replace" and p.provider == "local" and not string.find(p.prompt or "", "%S") then
				err:set("Describe the new background")
				return
			end
			go()
		end

		local function pick_background()
			ui.open_files({ title = "Choose a background image" }):after(function(files: any)
				if not files or not files[1] then
					return
				end
				require("./assets").read_base64(files[1], function(b64: string?)
					if not b64 then
						ctx.toast("Couldn't read this image", nil, "danger")
						return
					end
					service():call("image_put", { did = props.did, base64 = b64 }):after(function(img: any)
						local p = table.clone(params:peek())
						p.provider, p.backgroundKey = "image", img.key
						params:set(p)
					end, function(e: any)
						ctx.toast("Couldn't use this image", tostring(e), "danger")
					end)
				end)
			end, function() end)
		end

		local function label(text: string): Node
			return ui.text { text, text_size = 12, color = L.muted, font = Look.UI }
		end
		local function numrow(id: string, text: string, key: string, lo: number, hi: number, step: number, unit: string?): Node
			return Kit.num(L, {
				id = id, label = text, tip = text, min = lo, max = hi, step = step, unit = unit,
				get = function(): number?
					return params:get()[key]
				end,
				set = function(v: number)
					set(key, math.clamp(v, lo, hi))
				end,
			})
		end

		local controls: { Node } = {}
		if op ~= "vectorize" then
			table.insert(controls, ui.row {
				w_full = true, gap = 6, items = "center",
				Kit.seg(L, {
					value = function(): any
						return brush:get()
					end,
					options = {
						{ value = "off", icon = "hand", tip = "Look" },
						{ value = "keep", icon = "pencil", tip = "Keep brush" },
						{ value = "erase", icon = "minus", tip = "Erase brush" },
					},
					commit = function(v: any)
						brush:set(v)
					end,
				}),
				ui.div { w = 92, Kit.num(L, { id = "imgedit-brush", label = "B", tip = "Brush size", min = 2, max = 400, step = 1, unit = "px",
					get = function(): number?
						return size:get()
					end,
					set = function(v: number)
						size:set(math.clamp(v, 2, 400))
					end }) },
				ui.div { grow = 1 },
				Kit.icon_btn(L, { icon = "undo", label = "Undo stroke", on_click = function()
					local list = table.clone(strokes:peek())
					table.remove(list)
					strokes:set(list)
				end }),
				Kit.icon_btn(L, { icon = "trash", label = "Clear strokes", on_click = function()
					strokes:set({})
				end }),
			})
			table.insert(controls, ui.row { w_full = true, gap = 6,
				ui.div { grow = 1, basis = 0, numrow("imgedit-tolerance", "T", "tolerance", 1, 100, 1) },
				ui.div { grow = 1, basis = 0, numrow("imgedit-feather", "F", "feather", 0, 40, 1, "px") },
				ui.div { grow = 1, basis = 0, numrow("imgedit-edge", "E", "edge", -10, 10, 1, "px") },
			})
			table.insert(controls, ui.row { w_full = true, gap = 12, wrap = true,
				Kit.check(L, { id = "imgedit-enclosed", label = "Remove enclosed areas",
					get = function(): boolean?
						return params:get().contiguous == false
					end,
					set = function(on: boolean)
						set("contiguous", not on)
					end }),
				Kit.check(L, { id = "imgedit-clean", label = "Clean edge colour",
					get = function(): boolean?
						return params:get().decontaminate ~= false
					end,
					set = function(on: boolean)
						set("decontaminate", on)
					end }),
			})
		end
		if op == "replace" then
			local opts = {
				{ value = "color", label = "Colour" },
				{ value = "image", label = "Image" },
				{ value = "local", label = "Model", tip = if info.localImage then "Local image model" else "No local image model is set up" },
				{ value = "agent", label = "Agent" },
			}
			table.insert(controls, ui.column { w_full = true, gap = 6,
				label("Background"),
				Kit.seg(L, {
					value = function(): any
						return params:get().provider
					end,
					options = opts,
					commit = function(v: any)
						if v == "local" and not info.localImage then
							ctx.toast("No local image model", "Pick Colour, Image or Agent, or set up a local model", "danger")
							return
						end
						set("provider", v)
						if v == "image" and not params:peek().backgroundKey then
							pick_background()
						end
					end,
				}),
				ui.presence(function(): string
					return params:get().provider
				end, function(which: string): Node
					if which == "color" then
						return Kit.field(L, { id = "imgedit-color", label = "#", tip = "Background colour",
							value = function(): string?
								return string.upper(string.sub(params:get().color or "#ffffff", 2))
							end,
							commit = function(text: string)
								local hex = string.match(text, "^#?(%x%x%x%x%x%x)$")
								if hex then
									set("color", "#" .. string.lower(hex))
								end
							end,
							leading = Kit.swatch(L, function(): string
								return params:get().color or "#ffffff"
							end) })
					elseif which == "image" then
						return Kit.button(L, { id = "imgedit-pick", label = if params:peek().backgroundKey then "Change image" else "Choose image", icon = "image", on_click = pick_background, grow = 1 })
					end
					local prompt = Kit.field(L, { id = "imgedit-prompt", label = "P", tip = "New background",
						placeholder = "Setting, surface, light, colours",
						value = function(): string?
							return params:get().prompt or ""
						end,
						commit = function(text: string)
							set("prompt", string.sub(text, 1, 1000))
						end })
					local models = info.providers or {}
					if which ~= "local" or #models < 2 then
						return prompt
					end
					-- several local image models: the choice goes with the job
					local mopts = { { value = "", label = "Auto", tip = "The first configured model" } }
					for i, m in models do
						if i > 3 then
							break
						end
						table.insert(mopts, { value = m.id, label = m.label, tip = if m.hint then `{m.label}, {m.hint}` else m.label })
					end
					return ui.column { id = "imgedit-model", w_full = true, gap = 6,
						Kit.seg(L, {
							value = function(): any
								return params:get().model or ""
							end,
							options = mopts,
							commit = function(v: any)
								set("model", if v == "" then nil else v)
							end,
						}),
						prompt,
					}
				end, { w_full = true }),
			})
		end
		if op == "vectorize" then
			table.insert(controls, ui.row { w_full = true, gap = 6,
				ui.div { grow = 1, basis = 0, numrow("imgedit-colors", "C", "colors", 2, 24, 1) },
				ui.div { grow = 1, basis = 0, numrow("imgedit-detail", "D", "detail", 1, 10, 1) },
				ui.div { grow = 1, basis = 0, numrow("imgedit-smooth", "S", "smooth", 0, 10, 1) },
			})
			table.insert(controls, ui.row { w_full = true, gap = 6, wrap = true,
				Kit.seg(L, {
					value = function(): any
						return params:get().background
					end,
					options = {
						{ value = "auto", label = "Auto" },
						{ value = "drop", label = "No backdrop" },
						{ value = "keep", label = "Backdrop" },
					},
					commit = function(v: any)
						set("background", v)
					end,
				}),
				Kit.seg(L, {
					value = function(): any
						return params:get().placement
					end,
					options = {
						{ value = "replace", label = "In place", tip = "Hide the image under the vector" },
						{ value = "beside", label = "Beside", tip = "Place the vector next to the image" },
					},
					commit = function(v: any)
						set("placement", v)
					end,
				}),
			})
		end

		-- what Apply saves, when that is smaller than the original (kept for Restore)
		local function reduced(): string
			local pv = preview:get()
			local aw = (pv and pv.apply_w) or (first and first.apply_w)
			local ah = (pv and pv.apply_h) or (first and first.apply_h)
			local sw = (pv and pv.source_w) or (first and first.w)
			local sh = (pv and pv.source_h) or (first and first.h)
			if op == "vectorize" or not (aw and sw and ah and sh) or aw >= sw then
				return ""
			end
			return `Saved at {aw} × {ah}, original {sw} × {sh} kept`
		end

		local n = #ids
		return ui.column {
			id = "imgedit-sheet",
			w_full = true, p = 12, gap = 10, font = Look.UI,
			ui.row { w_full = true, gap = 8, items = "center",
				Kit.icon(spec.icon, 14),
				ui.text { spec.title, text_size = 13, weight = 600, color = L.fg, grow = 1, truncate = true },
				ui.presence(function(): string
					return if busy:get() then "busy" else ""
				end, function(b: string): Node
					return if b == "busy" then ui.div { color = L.muted, Kit.icon("loader", 14) } else ui.div {}
				end),
				Kit.icon_btn(L, { icon = "x", label = "Close", on_click = function()
					if first then
						service():call("imgedit_drop_preview", { did = props.did, layer = first.id })
					end
					props.close()
				end }),
			},
			ui.overlay {
				id = "imgedit-preview",
				w = W, h = H, rounded = 10,
				cursor = "crosshair",
				on_press = press, on_pointer_move = move, on_release = release,
				ui.canvas { w = W, h = H, draw = function(c: any)
					draw(c)
				end },
			},
			ui.row { w_full = true, gap = 6, items = "center",
				Kit.seg(L, {
					value = function(): any
						return view:get()
					end,
					options = { { value = "original", label = "Original" }, { value = "result", label = "Result" } },
					commit = function(v: any)
						view:set(v)
					end,
				}),
				ui.div { grow = 1 },
				ui.text { function(): string
					local e = err:get()
					if e ~= "" then
						return e
					end
					local pv = preview:get()
					if pv and op == "vectorize" then
						return `{#(pv.layers or {})} colours, {pv.points or 0} points`
					end
					return ""
				end, text_size = 12, color = function(): string
					return if err:get() ~= "" then L.danger else L.muted
				end, truncate = true, min_w = 0 },
			},
			ui.presence(reduced, function(text: string): Node
				if text == "" then
					return ui.div {}
				end
				return ui.row { id = "imgedit-reduced", w_full = true, gap = 6, items = "center", color = L.muted,
					Kit.icon("info", 12),
					ui.text { text, text_size = 12, color = L.muted, truncate = true, grow = 1, min_w = 0 },
				}
			end, { w_full = true }),
			ui.column(table.move(controls, 1, #controls, 1, { w_full = true, gap = 8 })),
			ui.row { w_full = true, gap = 8,
				Kit.button(L, { id = "imgedit-cancel", label = "Cancel", grow = 1, on_click = function()
					if first then
						service():call("imgedit_drop_preview", { did = props.did, layer = first.id })
					end
					props.close()
				end }),
				Kit.button(L, { id = "imgedit-apply", kind = "primary", grow = 1, disabled = first == nil,
					label = if n > 1 then `Apply to {n} layers` else "Apply", icon = spec.icon, on_click = apply }),
			},
		}
	end)({})
end

return M
