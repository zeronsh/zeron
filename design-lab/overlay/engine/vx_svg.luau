--!nonstrict
-- One frame as a standalone SVG document (lane 22, audit 143). Shapes,
-- gradients, strokes (alignment kept), shadows and blur as SVG filters,
-- icons and outlined text as paths, pictures embedded. What SVG can't say
-- is a raster piece: `<image data-vx-slot="N">`, filled by the window.
-- Pure.
--
--   local svg, report = VxSvg.document(frame, { fonts, measure, outline, slots, image, mesh })
--   (mesh: the export's List.mesh_budget, shared by all its frames)
--   frame = { id, name, x, y, w, h, items }  (engine/vx_scene.luau)
--   opts.image(src) -> mime, base64 | nil    (a stored picture's bytes)

local Geom = require("./vx_geom")
local List = require("./vx_list")

local M = {}
local num = Geom.num

function M.escape(s: string): string
	s = string.gsub(s, "&", "&amp;")
	s = string.gsub(s, "<", "&lt;")
	s = string.gsub(s, ">", "&gt;")
	s = string.gsub(s, '"', "&quot;")
	-- (control characters other than tab and newline aren't XML)
	s = string.gsub(s, "[%z\1-\8\11\12\14-\31]", "")
	return s
end
local esc = M.escape

local function hex(r: number, g: number, b: number): string
	return string.format("#%02x%02x%02x", math.floor(r * 255 + 0.5), math.floor(g * 255 + 0.5), math.floor(b * 255 + 0.5))
end

local CSS_BLEND = {
	multiply = "multiply", screen = "screen", overlay = "overlay", darken = "darken", lighten = "lighten",
	colorDodge = "color-dodge", colorBurn = "color-burn", hardLight = "hard-light", softLight = "soft-light",
	difference = "difference", exclusion = "exclusion", hue = "hue", saturation = "saturation", color = "color",
	luminosity = "luminosity", linearDodge = "plus-lighter",
}

function M.document(frame: any, opts: any): (string, any)
	opts = opts or {}
	local ops, report = List.build(frame, {
		target = "svg", fonts = opts.fonts, measure = opts.measure, outline = opts.outline ~= false,
		slots = opts.slots == true,
	})
	local defs = {}
	local body = {}
	local nid = 0
	local mesh_budget = nil -- (the export's, opts.mesh, shared by its frames)
	local function id(prefix: string): string
		nid += 1
		return `{prefix}{nid}`
	end
	local function paint_attr(p: any, what: string): string
		if p.k == "solid" then
			local s = `{what}="{hex(p.r, p.g, p.b)}"`
			if p.a < 0.999 then
				s ..= ` {what}-opacity="{num(p.a)}"`
			end
			return s
		end
		local gid = id("g")
		local stops = {}
		for _, s in p.stops do
			local o = if s.a < 0.999 then ` stop-opacity="{num(s.a)}"` else ""
			table.insert(stops, `<stop offset="{num(s.pos)}" stop-color="{hex(s.r, s.g, s.b)}"{o}/>`)
		end
		if p.k == "linear" then
			table.insert(defs, `<linearGradient id="{gid}" gradientUnits="userSpaceOnUse" x1="{num(p.x1)}" y1="{num(p.y1)}" x2="{num(p.x2)}" y2="{num(p.y2)}">{table.concat(stops)}</linearGradient>`)
		else
			local m = p.m
			table.insert(defs, `<radialGradient id="{gid}" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1" gradientTransform="matrix({num(m.a)} {num(m.b)} {num(m.c)} {num(m.d)} {num(m.e)} {num(m.f)})">{table.concat(stops)}</radialGradient>`)
		end
		return `{what}="url(#{gid})"`
	end
	local function blend(p: any): string
		local b = p and p.blend and CSS_BLEND[p.blend]
		return if b then ` style="mix-blend-mode:{b}"` else ""
	end
	local function clip_def(cmds: { any }, rule: string?, outside: boolean?): string
		local cid = id("c")
		local d = Geom.svg_d(cmds)
		if outside then
			d = "M-1e5 -1e5 H1e5 V1e5 H-1e5 Z " .. d
			rule = "evenodd"
		end
		table.insert(defs, `<clipPath id="{cid}" clipPathUnits="userSpaceOnUse"><path d="{d}"{if rule == "evenodd" then ' clip-rule="evenodd"' else ""}/></clipPath>`)
		return cid
	end
	local depth = 0
	for _, op in ops do
		local k = op.k
		if k == "push" then
			local attrs = {}
			if op.clip then
				table.insert(attrs, `clip-path="url(#{clip_def(op.clip, op.rule)})"`)
			end
			if op.blur then
				local fid = id("f")
				table.insert(defs, `<filter id="{fid}" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="{num(op.blur / 2)}"/></filter>`)
				table.insert(attrs, `filter="url(#{fid})"`)
			end
			if op.name and not op.clip then
				table.insert(attrs, `data-name="{esc(tostring(op.name))}"`)
			end
			table.insert(body, `<g{if #attrs > 0 then " " .. table.concat(attrs, " ") else ""}>`)
			depth += 1
		elseif k == "pop" then
			table.insert(body, "</g>")
			depth -= 1
		elseif k == "fill" and op.paint.k == "mesh" then
			-- (SVG has no mesh renderers draw: the format's own raster of it, lane
			-- 11's, inside the shape, under the layer's transform)
			local p = op.paint
			mesh_budget = mesh_budget or opts.mesh or List.mesh_budget(opts)
			local b64, _, _, flag = List.mesh_png(p, mesh_budget)
			if b64 then
				local m = p.m
				if flag == "reduced" then
					List.warn(report, List.MESH_REDUCED)
				end
				table.insert(body, `<g clip-path="url(#{clip_def(op.cmds, op.rule)})"{blend(p)}><image data-vx-mesh="1" transform="matrix({num(m.a)} {num(m.b)} {num(m.c)} {num(m.d)} {num(m.e)} {num(m.f)})" width="{num(p.w)}" height="{num(p.h)}" preserveAspectRatio="none" href="data:image/png;base64,{b64}"/></g>`)
			else
				-- (never silent: counted, so the export fails unless partial)
				List.warn(report, "A mesh gradient couldn't be drawn and is left out")
				List.warn(report, `A mesh gradient is left out: {flag}`)
				report.dropped = report.dropped or {}
				table.insert(report.dropped, "a mesh gradient")
			end
		elseif k == "fill" then
			local rule = if op.rule == "evenodd" then ' fill-rule="evenodd"' else ""
			table.insert(body, `<path d="{Geom.svg_d(op.cmds)}" {paint_attr(op.paint, "fill")}{rule}{blend(op.paint)}/>`)
		elseif k == "stroke" then
			local attrs = { `fill="none"`, paint_attr(op.paint, "stroke"), `stroke-width="{num(op.width)}"` }
			if op.dash then
				local d = {}
				for _, v in op.dash do
					table.insert(d, num(tonumber(v) or 0))
				end
				table.insert(attrs, `stroke-dasharray="{table.concat(d, " ")}"`)
			end
			if op.cap then
				table.insert(attrs, `stroke-linecap="{op.cap}"`)
			end
			if op.join then
				table.insert(attrs, `stroke-linejoin="{op.join}"`)
			end
			local path = `<path d="{Geom.svg_d(op.cmds)}" {table.concat(attrs, " ")}/>`
			if op.clip then
				path = `<g clip-path="url(#{clip_def(op.clip.cmds, op.clip.rule, op.clip.outside)})">{path}</g>`
			end
			table.insert(body, path)
		elseif k == "shadow" then
			local fid = id("s")
			local sd = num(op.blur / 2)
			if op.inner then
				-- the shape's complement, offset and blurred, kept inside the shape
				local cid = clip_def(op.outline, op.rule)
				table.insert(defs, `<filter id="{fid}" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="{sd}"/></filter>`)
				local d = "M-1e4 -1e4 H1e4 V1e4 H-1e4 Z " .. Geom.svg_d(op.cmds)
				table.insert(body, `<g clip-path="url(#{cid})"><path d="{d}" fill-rule="evenodd" transform="translate({num(op.x)} {num(op.y)})" {paint_attr(op.paint, "fill")} filter="url(#{fid})"/></g>`)
			else
				table.insert(defs, `<filter id="{fid}" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="{sd}"/></filter>`)
				local f = if op.blur > 0 then ` filter="url(#{fid})"` else ""
				table.insert(body, `<path d="{Geom.svg_d(op.cmds)}" transform="translate({num(op.x)} {num(op.y)})" {paint_attr(op.paint, "fill")}{f}{blend(op)}/>`)
			end
		elseif k == "image" then
			local mime, b64, pw, ph = nil, nil, nil, nil
			if opts.image then
				mime, b64, pw, ph = opts.image(op.src)
			end
			-- (a crop, lane 12: the picture at its pixel size under the crop's matrix)
			local g = if b64 then List.crop_place(op, pw, ph) else nil
			if not b64 then
				List.warn(report, "A picture that isn't stored here is left out")
			elseif g == false then
				List.warn(report, List.CROP_WARN)
			elseif g then
				local m = g.m
				local cid = clip_def(op.clip, op.rule)
				local o = if op.a < 0.999 then ` opacity="{num(op.a)}"` else ""
				local img = `<image transform="matrix({num(m.a)} {num(m.b)} {num(m.c)} {num(m.d)} {num(m.e)} {num(m.f)})" width="{num(g.w)}" height="{num(g.h)}" preserveAspectRatio="none"{o} href="data:{mime};base64,{b64}"/>`
				if g.clip then
					img = `<g clip-path="url(#{clip_def(g.clip)})">{img}</g>`
				end
				table.insert(body, `<g clip-path="url(#{cid})">{img}</g>`)
			else
				local par = if op.mode == "contain" then "xMidYMid meet" elseif op.mode == "stretch" then "none" else "xMidYMid slice"
				local m = op.m
				local cid = clip_def(op.clip, op.rule)
				local o = if op.a < 0.999 then ` opacity="{num(op.a)}"` else ""
				table.insert(body, `<g clip-path="url(#{cid})"><image transform="matrix({num(m.a)} {num(m.b)} {num(m.c)} {num(m.d)} {num(m.e)} {num(m.f)})" width="{num(op.w)}" height="{num(op.h)}" preserveAspectRatio="{par}"{o} href="data:{mime};base64,{b64}"/></g>`)
			end
		elseif k == "text" then
			if op.cmds then
				if #op.cmds > 0 then
					table.insert(body, `<path d="{Geom.svg_d(op.cmds)}" {paint_attr(op.paint, "fill")} data-text="{esc(op.it.text.s)}"/>`)
				end
			else
				local t = op.it.text
				local m = op.m
				local attrs = {
					`transform="matrix({num(m.a)} {num(m.b)} {num(m.c)} {num(m.d)} {num(m.e)} {num(m.f)})"`,
					`font-family="{esc(t.font or "sans-serif")}, sans-serif"`,
					`font-size="{num(t.size or 14)}"`,
					paint_attr(op.paint, "fill"),
					'xml:space="preserve"',
				}
				if (t.weight or 400) ~= 400 then
					table.insert(attrs, `font-weight="{t.weight}"`)
				end
				if t.italic then
					table.insert(attrs, 'font-style="italic"')
				end
				if (t.ls or 0) ~= 0 then
					table.insert(attrs, `letter-spacing="{num(t.ls)}"`)
				end
				local spans = {}
				for _, line in op.lay.lines do
					if #line.cps > 0 then
						local s = utf8.char(table.unpack(line.cps))
						local fit = if opts.measure and #line.cps > 1 and line.w > 0 then ` textLength="{num(line.w)}" lengthAdjust="spacingAndGlyphs"` else ""
						table.insert(spans, `<tspan x="{num(line.x)}" y="{num(line.base)}"{fit}>{esc((string.gsub(s, "%s+$", "")))}</tspan>`)
					end
				end
				table.insert(body, `<text {table.concat(attrs, " ")}>{table.concat(spans)}</text>`)
			end
			for _, d in op.deco do
				local cmds = Geom.map({ { "M", d[1], d[2] - d[4] / 2 }, { "L", d[1] + d[3], d[2] - d[4] / 2 }, { "L", d[1] + d[3], d[2] + d[4] / 2 }, { "L", d[1], d[2] + d[4] / 2 }, { "Z" } }, op.m)
				table.insert(body, `<path d="{Geom.svg_d(cmds)}" {paint_attr(op.paint, "fill")}/>`)
			end
		elseif k == "slot" then
			local o = if op.a < 0.999 then ` opacity="{num(op.a)}"` else ""
			local img = `<image data-vx-slot="{op.slot}" x="{num(op.x)}" y="{num(op.y)}" width="{num(op.w)}" height="{num(op.h)}"{o} preserveAspectRatio="none" href=""/>`
			if op.clip then
				img = `<g clip-path="url(#{clip_def(op.clip, op.rule)})">{img}</g>`
			end
			table.insert(body, img)
		end
	end
	while depth > 0 do
		table.insert(body, "</g>")
		depth -= 1
	end
	local w, h = math.max(frame.w or 1, 0.01), math.max(frame.h or 1, 0.01)
	local head = {
		`<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{num(w)}" height="{num(h)}" viewBox="0 0 {num(w)} {num(h)}">`,
		`<title>{esc(frame.name or "Frame")}</title>`,
	}
	if #defs > 0 then
		table.insert(head, "<defs>" .. table.concat(defs) .. "</defs>")
	end
	local svg = table.concat(head) .. table.concat(body) .. "</svg>\n"
	report.warnings_list = report.order
	return svg, report
end

-- The SVG with its raster pieces filled: `pieces[slot] = base64 PNG`. A
-- piece left out keeps its empty image (and is said by the caller).
function M.fill_slots(svg: string, pieces: { [number]: string }): (string, number)
	local missing = 0
	local out = string.gsub(svg, '<image data%-vx%-slot="(%d+)"([^>]-) href=""/>', function(n: string, rest: string)
		local b64 = pieces[tonumber(n) :: number]
		if not b64 then
			missing += 1
			return `<image data-vx-slot="{n}"{rest} href=""/>`
		end
		return `<image data-vx-slot="{n}"{rest} href="data:image/png;base64,{b64}"/>`
	end)
	return out, missing
end

return M
