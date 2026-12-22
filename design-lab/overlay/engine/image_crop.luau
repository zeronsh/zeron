--!strict
-- Nondestructive image crop for image fills (version 2.x `transform`).
--
-- A file image fill may carry `transform = {a, b, c, d, tx, ty}`: it maps
-- normalized image coordinates (0..1 across the picture) into the crop's 0..1
-- box, so {2, 0, 0, 1, -1, 0} is the right half. The fill's mode then fits the
-- crop into the shape as it would a whole picture. The stored pixels never
-- change: the crop is only this matrix, kept on the fill, written back to the file format
-- unchanged, and read by the board, PNG/PDF export and HTML export alike.
--
-- Here a crop is `{ x, y, w, h }` in normalized image coordinates (the part of
-- the picture shown). Rotated or mirrored matrices (Figma imports) are read as
-- the upright box around their crop: `from_transform` says so in its second
-- result.

local M = {}

-- `m`: on a crop read from a rotated, skewed or mirrored matrix, that matrix (exports draw the turn).
export type Crop = { x: number, y: number, w: number, h: number, m: { number }? }
export type Rect = { x: number, y: number, w: number, h: number }

local EPS = 1e-6
-- The smallest crop side, as a fraction of the picture (the format's minimum handle
-- distance is a pixel; a fraction keeps the math away from zero).
M.MIN = 0.01

local function finite(v: any): boolean
	return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

-- The matrix of a fill, or nil (absent, malformed or identity).
function M.matrix(t: any): { number }?
	if type(t) ~= "table" or #t ~= 6 then
		return nil
	end
	for i = 1, 6 do
		if not finite(t[i]) then
			return nil
		end
	end
	return { t[1], t[2], t[3], t[4], t[5], t[6] }
end

function M.is_identity(t: any): boolean
	local m = M.matrix(t)
	if not m then
		return true
	end
	return math.abs(m[1] - 1) < EPS and math.abs(m[2]) < EPS and math.abs(m[3]) < EPS
		and math.abs(m[4] - 1) < EPS and math.abs(m[5]) < EPS and math.abs(m[6]) < EPS
end

-- (crop, approximated) from a fill's transform. nil for none or identity, or
-- a degenerate matrix. `approximated` is true when the matrix rotates, skews
-- or mirrors: the crop is then the upright box around the crop's corners.
function M.from_transform(t: any): (Crop?, boolean)
	local m = M.matrix(t)
	if not m or M.is_identity(m) then
		return nil, false
	end
	local a, b, c, d, tx, ty = m[1], m[2], m[3], m[4], m[5], m[6]
	local det = a * d - b * c
	if math.abs(det) < 1e-12 then
		return nil, false
	end
	if math.abs(b) < EPS and math.abs(c) < EPS and a > 0 and d > 0 then
		return { x = -tx / a, y = -ty / d, w = 1 / a, h = 1 / d }, false
	end
	-- The crop box's corners (0..1) back in image coordinates: the inverse.
	local ia, ib, ic, id = d / det, -b / det, -c / det, a / det
	local ie, iff = -(ia * tx + ic * ty), -(ib * tx + id * ty)
	local x0: number, y0: number, x1: number, y1: number = math.huge, math.huge, -math.huge, -math.huge
	for k = 0, 3 do
		local u, v = k % 2, k // 2
		local x = ia * u + ic * v + ie
		local y = ib * u + id * v + iff
		x0, y0, x1, y1 = math.min(x0, x), math.min(y0, y), math.max(x1, x), math.max(y1, y)
	end
	local bw: number, bh: number = (x1 :: number) - (x0 :: number), (y1 :: number) - (y0 :: number)
	if bw < EPS or bh < EPS then
		return nil, false
	end
	return { x = x0 :: number, y = y0 :: number, w = bw, h = bh, m = m }, true
end

local function round(v: number): number
	-- 6 decimals: stable documents, no float noise in diffs.
	local r = math.floor(v * 1e6 + 0.5) / 1e6
	return if r == 0 then 0 else r
end

-- A fill's transform for `crop`, or nil for the whole picture.
function M.to_transform(crop: Crop?): { number }?
	if not crop then
		return nil
	end
	local w, h = math.max(crop.w, EPS), math.max(crop.h, EPS)
	local t = { round(1 / w), 0, 0, round(1 / h), round(-crop.x / w), round(-crop.y / h) }
	if M.is_identity(t) then
		return nil
	end
	return t
end

function M.is_full(crop: Crop?): boolean
	return crop == nil
		or (math.abs(crop.x) < 1e-4 and math.abs(crop.y) < 1e-4 and math.abs(crop.w - 1) < 1e-4 and math.abs(crop.h - 1) < 1e-4)
end

-- Kept inside the picture and at least M.MIN a side (the editor's rule; the format's
-- cover mode keeps a crop inside the image too).
function M.clamp(crop: Crop): Crop
	local function n(v: any, default: number): number
		return if finite(v) then v :: number else default
	end
	local w = math.clamp(n(crop.w, 1), M.MIN, 1)
	local h = math.clamp(n(crop.h, 1), M.MIN, 1)
	local x = math.clamp(n(crop.x, 0), 0, 1 - w)
	local y = math.clamp(n(crop.y, 0), 0, 1 - h)
	return { x = x, y = y, w = w, h = h }
end

-- Where the whole picture goes, and the part of the box it may show, for a
-- box `bw` x `bh`, a picture `iw` x `ih` pixels, a crop and a mode ("cover",
-- "contain" or "stretch"). Both rectangles are relative to the box's top
-- left. `shown` is the crop's own rectangle inside the box: the picture is
-- clipped to it (and to the shape). Nil when there is nothing to draw.
function M.place(bw: number, bh: number, iw: number, ih: number, crop: Crop?, mode: string?): (Rect?, Rect?)
	if not (bw > 0 and bh > 0 and iw > 0 and ih > 0) then
		return nil, nil
	end
	local c = crop or { x = 0, y = 0, w = 1, h = 1 }
	if not (c.w > 0 and c.h > 0) then
		return nil, nil
	end
	local cw, ch = c.w * iw, c.h * ih
	local sx, sy
	if mode == "stretch" then
		sx, sy = bw / cw, bh / ch
	elseif mode == "contain" then
		local s = math.min(bw / cw, bh / ch)
		sx, sy = s, s
	else
		local s = math.max(bw / cw, bh / ch)
		sx, sy = s, s
	end
	local rw, rh = cw * sx, ch * sy
	local ox, oy = (bw - rw) / 2, (bh - rh) / 2
	local image = { x = ox - c.x * iw * sx, y = oy - c.y * ih * sy, w = iw * sx, h = ih * sy }
	local x0, y0 = math.max(0, ox), math.max(0, oy)
	local x1, y1 = math.min(bw, ox + rw), math.min(bh, oy + rh)
	if x1 - x0 <= 0 or y1 - y0 <= 0 then
		return nil, nil
	end
	return image, { x = x0, y = y0, w = x1 - x0, h = y1 - y0 }
end

-- Whether `shown` covers the whole box (no clip needed beyond the shape).
function M.covers(shown: Rect, bw: number, bh: number): boolean
	return shown.x <= 1e-3 and shown.y <= 1e-3 and shown.x + shown.w >= bw - 1e-3 and shown.y + shown.h >= bh - 1e-3
end

-- CSS background parts `position / size` for a cropped picture in a box of
-- `bw` x `bh` (nil when the box is unknown), or nil when CSS can't say it.
-- Stretch needs no pixel size; cover and contain use the picture's size.
function M.css(crop: Crop, mode: string?, bw: number?, bh: number?, iw: number?, ih: number?): string?
	local function n(v: number): string
		local r = math.floor(v * 1000 + 0.5) / 1000
		return if r == math.floor(r) then tostring(math.floor(r)) else tostring(r)
	end
	if bw and bh and bw > 0 and bh > 0 and iw and ih and iw > 0 and ih > 0 then
		local image = M.place(bw, bh, iw, ih, crop, mode)
		if not image then
			return nil
		end
		return `{n(image.x)}px {n(image.y)}px / {n(image.w)}px {n(image.h)}px`
	end
	if mode ~= "stretch" and not (iw and ih and iw > 0 and ih > 0) then
		-- (No pixel size: the crop's aspect is unknown, drawn as stretch.)
		mode = "stretch"
	end
	if mode == "stretch" then
		local function pos(o: number, s: number): string
			return if math.abs(1 - s) < 1e-9 then "0%" else `{n(o / (1 - s) * 100)}%`
		end
		return `{pos(crop.x, crop.w)} {pos(crop.y, crop.h)} / {n(100 / crop.w)}% {n(100 / crop.h)}%`
	end
	return nil
end

-- A crop of the given aspect (width / height in picture pixels) as large as
-- fits inside `crop`, centred on it. Used by the editor's ratio presets.
function M.with_aspect(crop: Crop, aspect: number, iw: number, ih: number): Crop
	if not (aspect > 0 and iw > 0 and ih > 0) then
		return crop
	end
	local cw, ch = crop.w * iw, crop.h * ih
	local w, h = cw, cw / aspect
	if h > ch then
		h, w = ch, ch * aspect
	end
	local nw, nh = w / iw, h / ih
	return M.clamp({ x = crop.x + (crop.w - nw) / 2, y = crop.y + (crop.h - nh) / 2, w = nw, h = nh })
end

-- Drag a crop handle. `handle` is "move" or a side/corner of "n s e w ne nw
-- se sw"; `dx`, `dy` are the pointer's travel in normalized image units;
-- `aspect` (picture pixels w/h, optional) keeps the shape for corners.
function M.drag(start: Crop, handle: string, dx: number, dy: number, aspect: number?, iw: number?, ih: number?): Crop
	if handle == "move" then
		return M.clamp({ x = start.x + dx, y = start.y + dy, w = start.w, h = start.h })
	end
	local x0, y0, x1, y1 = start.x, start.y, start.x + start.w, start.y + start.h
	local has = function(ch: string): boolean
		return string.find(handle, ch, 1, true) ~= nil
	end
	if has("w") then
		x0 = math.clamp(x0 + dx, 0, x1 - M.MIN)
	end
	if has("e") then
		x1 = math.clamp(x1 + dx, x0 + M.MIN, 1)
	end
	if has("n") then
		y0 = math.clamp(y0 + dy, 0, y1 - M.MIN)
	end
	if has("s") then
		y1 = math.clamp(y1 + dy, y0 + M.MIN, 1)
	end
	local out: Crop = { x = x0, y = y0, w = x1 - x0, h = y1 - y0 }
	if aspect and aspect > 0 and iw and ih and iw > 0 and ih > 0 and #handle == 2 then
		-- Corner with a fixed ratio: the larger change wins, anchored at the
		-- opposite corner.
		local w, h = out.w * iw, out.h * ih
		if w / h > aspect then
			w = h * aspect
		else
			h = w / aspect
		end
		local nw, nh = w / iw, h / ih
		local ax = if has("w") then start.x + start.w else start.x
		local ay = if has("n") then start.y + start.h else start.y
		local nx = if has("w") then ax - nw else ax
		local ny = if has("n") then ay - nh else ay
		if nx < 0 or ny < 0 or nx + nw > 1 or ny + nh > 1 then
			return start
		end
		out = { x = nx, y = ny, w = nw, h = nh } :: Crop
	end
	return M.clamp(out)
end

-- The whole geometry of a cropped picture in a box `bw` x `bh`, for exports that can draw a
-- matrix (SVG, PDF, PNG, HTML layers): `m` = { a, b, c, d, e, f } maps the picture's pixels
-- (0..iw, 0..ih; x' = a x + c y + e, y' = b x + d y + f) into the box, turns and mirrors
-- included; `clip` is the crop's own rectangle when it doesn't fill the box (Fit), else nil.
-- The shape's outline clips as well. Upright crops land exactly where `place` puts them.
-- Nil without a pixel size or with a degenerate matrix.
function M.geometry(crop: Crop?, mode: string?, bw: number, bh: number, iw: number?, ih: number?): any
	if not (iw and ih and iw > 0 and ih > 0 and bw > 0 and bh > 0) then
		return nil
	end
	local t = crop and crop.m
	if not t then
		local c = crop or { x = 0, y = 0, w = 1, h = 1 }
		if not (c.w > 0 and c.h > 0) then
			return nil
		end
		t = { 1 / c.w, 0, 0, 1 / c.h, -c.x / c.w, -c.y / c.h }
	end
	local tt = t :: { number }
	local a, b, c, d, tx, ty = tt[1], tt[2], tt[3], tt[4], tt[5], tt[6]
	local det = a * d - b * c
	if math.abs(det) < 1e-12 then
		return nil
	end
	-- the crop box's sides back in picture pixels give its size there
	local ia, ib, ic, id = d / det, -b / det, -c / det, a / det
	local cw = math.sqrt((ia * iw) ^ 2 + (ib * ih) ^ 2)
	local ch = math.sqrt((ic * iw) ^ 2 + (id * ih) ^ 2)
	if not (cw > 0 and ch > 0) then
		return nil
	end
	local sx, sy
	if mode == "stretch" then
		sx, sy = bw / cw, bh / ch
	elseif mode == "contain" then
		local s = math.min(bw / cw, bh / ch)
		sx, sy = s, s
	else
		local s = math.max(bw / cw, bh / ch)
		sx, sy = s, s
	end
	local rw, rh = cw * sx, ch * sy
	local ox, oy = (bw - rw) / 2, (bh - rh) / 2
	local m = { rw * a / iw, rh * b / iw, rw * c / ih, rh * d / ih, ox + rw * tx, oy + rh * ty }
	local clip = nil
	local x0, y0 = math.max(0, ox), math.max(0, oy)
	local x1, y1 = math.min(bw, ox + rw), math.min(bh, oy + rh)
	if x1 - x0 <= 0 or y1 - y0 <= 0 then
		return nil
	end
	local shown = { x = x0, y = y0, w = x1 - x0, h = y1 - y0 }
	if not M.covers(shown, bw, bh) then
		clip = shown
	end
	return { m = m, w = iw, h = ih, clip = clip }
end

-- HTML for the turned (rotated, skewed or mirrored) cropped pictures among `paints` (scene paints,
-- top last), which CSS backgrounds can't draw: absolutely placed layers inside the element, each
-- a picture-sized box with the geometry's matrix, clipped to the element (and to a Fit crop's
-- box). `quote` and `escape` are the exporter's, so a share's picture swap finds the urls. Nil
-- when there are none; the exporter leaves those paints out of the background.
function M.html_layers(paints: any, box: any, quote: (string) -> string, escape: (string) -> string): string?
	if type(paints) ~= "table" or type(box) ~= "table" then
		return nil
	end
	local function n(v: number): string
		local r = math.floor(v * 10000 + 0.5) / 10000
		if r == 0 then
			return "0"
		end
		return if r == math.floor(r) then tostring(math.floor(r)) else tostring(r)
	end
	local out = {}
	for _, p in paints do
		if M.is_turned(p) then
			local g = M.geometry(p.crop, p.mode, box.w, box.h, p.iw, p.ih)
			if g then
				local url = if string.sub(p.src, 1, 8) == "missing:" then string.sub(p.src, 9) else p.src
				local m, dx, dy = g.m, 0, 0
				local open, close = "", ""
				if g.clip then
					dx, dy = g.clip.x, g.clip.y
					open = `<div style="position:absolute;left:{n(g.clip.x)}px;top:{n(g.clip.y)}px;width:{n(g.clip.w)}px;height:{n(g.clip.h)}px;overflow:hidden">`
					close = "</div>"
				end
				local op = if p.op and p.op < 1 then `;opacity:{n(p.op)}` else ""
				table.insert(out, `<div aria-hidden="true" style="position:absolute;inset:0;overflow:hidden;border-radius:inherit;pointer-events:none{op}">`
					.. open
					.. `<div style="position:absolute;left:0;top:0;width:{n(g.w)}px;height:{n(g.h)}px;`
					.. escape(`background:url({quote(url)}) 0 0 / 100% 100% no-repeat;`)
					.. `transform-origin:0 0;transform:matrix({n(m[1])},{n(m[2])},{n(m[3])},{n(m[4])},{n(m[5] - dx)},{n(m[6] - dy)})"></div>`
					.. close .. "</div>")
			end
		end
	end
	return if #out > 0 then table.concat(out) else nil
end

-- Whether a scene paint is a cropped picture whose matrix turns, skews or mirrors it (with its
-- pixel size known, so exports can draw the turn).
function M.is_turned(p: any): boolean
	return type(p) == "table" and p.k == "image" and type(p.crop) == "table" and p.crop.m ~= nil
		and type(p.iw) == "number" and type(p.ih) == "number" and p.iw > 0 and p.ih > 0
end

-- A Design's image links (engine/images `links`) for the doc HTML export was handed: the
-- exports that don't pass `sizes` (agent, handoff, share) find their pictures' sizes this way.
-- Nil outside the service or for a doc no open Design holds.
function M.doc_links(doc: any): any
	if type(doc) ~= "table" then
		return nil
	end
	local ok, links = pcall(function()
		local did = require("./designs").did_of(doc)
		return if did then require("./images").links(did) else nil
	end)
	return if ok then links else nil
end

-- Only the "\0size\0"-keyed entries of a Design's image links (engine/images
-- `links`), for HTML export: crops know their picture's aspect while every
-- url stays as written. Nil when there are none.
function M.sizes_only(links: any): { [string]: string }?
	if type(links) ~= "table" then
		return nil
	end
	local out, any = {}, false
	for k, v in links do
		if type(k) == "string" and type(v) == "string" and string.sub(k, 1, 6) == "\0size\0" then
			out[k], any = v, true
		end
	end
	return if any then out else nil
end

-- Export.html's `images` for Scene.items: `opts.sizes` (an image links map) or the doc's own
-- Design's, sizes only, found once per export: `per_call` is a table of that export alone.
local export_memo: { [any]: { v: any } } = setmetatable({}, { __mode = "k" }) :: any
function M.export_sizes(doc: any, opts: any, per_call: any): { [string]: string }?
	local m = if type(per_call) == "table" then export_memo[per_call] else nil
	if m == nil then
		m = { v = M.sizes_only((type(opts) == "table" and opts.sizes) or M.doc_links(doc)) }
		if type(per_call) == "table" then
			export_memo[per_call] = m
		end
	end
	return (m :: any).v
end

-- HTML export of a Fit (contain) crop: CSS can't clip one background layer
-- to a box of its own, but it can clip a layer to the content box. For the
-- one cropped Fit picture among `paints` (scene paints, top last) whose crop
-- doesn't fill `box`, the padding that makes the content box the crop's box
-- and the per-layer `background-clip` list (layers top first, as export
-- writes them). Nil when no paint needs it, or more than one does.
function M.fit_clip(paints: any, box: any): (string?, string?)
	if type(paints) ~= "table" or type(box) ~= "table" or not (box.w and box.h and box.w > 0 and box.h > 0) then
		return nil, nil
	end
	local found: number? = nil
	local shown: Rect? = nil
	for i, p in paints do
		if type(p) == "table" and p.k == "image" and p.mode == "contain" and p.crop and not p.crop.m and p.iw and p.ih then
			local _, s = M.place(box.w, box.h, p.iw, p.ih, p.crop, p.mode)
			if s and not M.covers(s, box.w, box.h) then
				if found then
					return nil, nil
				end
				found, shown = i, s
			end
		end
	end
	if not found or not shown then
		return nil, nil
	end
	local function n(v: number): string
		local r = math.floor(math.max(0, v) * 1000 + 0.5) / 1000
		return (if r == math.floor(r) then tostring(math.floor(r)) else tostring(r)) .. "px"
	end
	local s = shown :: Rect
	local padding = `{n(s.y)} {n(box.w - s.x - s.w)} {n(box.h - s.y - s.h)} {n(s.x)}`
	local clips = {}
	for i = #paints, 1, -1 do
		table.insert(clips, if i == found then "content-box" else "border-box")
	end
	return padding, table.concat(clips, ", ")
end

-- A crop edit on a fill whose matrix rotates, skews or mirrors: the same
-- matrix with its shown region moved from the upright box `from` to `to`
-- (both normalized image boxes), so the turn or mirror is kept. Nil when the
-- result is the identity.
function M.retarget(t: any, from: Crop, to: Crop): { number }?
	local m = M.matrix(t)
	if not m then
		return M.to_transform(to)
	end
	local a, b, c, d, tx, ty = m[1], m[2], m[3], m[4], m[5], m[6]
	local kx, ky = from.w / math.max(to.w, EPS), from.h / math.max(to.h, EPS)
	local qx, qy = from.x - to.x * kx, from.y - to.y * ky
	local out = { round(a * kx), round(b * kx), round(c * ky), round(d * ky), round(a * qx + c * qy + tx), round(b * qx + d * qy + ty) }
	if M.is_identity(out) then
		return nil
	end
	return out
end

return M
