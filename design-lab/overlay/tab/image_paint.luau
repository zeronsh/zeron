--!nonstrict
-- Image fills on the board, PNG/PDF export and screenshots (draw.luau calls
-- this in place of a bare `c:image`): the fill's nondestructive crop
-- (engine/image_crop.luau) and the shape's outline as the picture's edge.
--
-- Kept on the direct GPU path wherever it can be: a rectangle with one radius
-- (and a circle, as a rectangle rounded by half its side) is the image's own
-- `radius` or a rounded-rectangle clip, both of which the direct renderer
-- draws. Only ovals, paths, polygons and rectangles with differing corners
-- clip to their outline, which the board renders on its tiled path. An
-- uncropped fill on a plain rectangle draws exactly as before.

local Crop = require("../engine/image_crop")

local M = {}

local function upright(m: any): boolean
	return math.abs(m.b) < 1e-9 and math.abs(m.c) < 1e-9 and math.abs(m.a - 1) < 1e-9 and math.abs(m.d - 1) < 1e-9
end

-- How the picture's edge follows the shape: (radius, path_clip).
--   radius: a uniform corner radius (0 for none) the image or a rect clip uses
--   path_clip: true when only the shape's own outline can clip it
function M.edge(it: any, m: any, w: number, h: number): (number, boolean)
	local sh = it.shape
	if not sh or not upright(m) then
		-- (Turned layers keep the upright box they always had.)
		local r = if sh and sh.k == "rect" and sh.r then sh.r[1] or 0 else 0
		return r, false
	end
	if sh.k == "rect" then
		local r = sh.r
		if not r or (r[1] == r[2] and r[2] == r[3] and r[3] == r[4]) then
			return math.max(0, math.min(if r then r[1] or 0 else 0, math.min(w, h) / 2)), false
		end
		return 0, true
	elseif sh.k == "ellipse" then
		local full = (sh.sweep or 360) >= 360 and (sh.inner or 0) <= 0
		if full and math.abs(w - h) < 0.5 then
			return math.min(w, h) / 2, false
		end
		return 0, true
	end
	return 0, true
end

local function dims(img: any): (number?, number?)
	if type(img) ~= "userdata" then
		return nil, nil
	end
	local ok, w, h = pcall(function()
		return img.w, img.h
	end)
	if ok and type(w) == "number" and type(h) == "number" and w > 0 and h > 0 then
		return w, h
	end
	return nil, nil
end
M.dims = dims

-- Draw `img` (a Bitmap or a source string) as fill paint `p` of item `it`
-- whose upright canvas box is x, y, w, h. `opts` is what draw.luau would
-- have passed to `c:image` ({ fit, radius, opacity }). `shape_path(it, m,
-- out)` is draw.luau's outline builder.
function M.draw(c: any, img: any, x: number, y: number, w: number, h: number, opts: any, p: any, it: any, m: any, shape_path: any)
	local radius, outline = M.edge(it, m, w, h)
	local iw, ih = dims(img)
	local crop = if iw and p.crop and not Crop.is_full(p.crop) then p.crop else nil
	local opacity = opts.opacity or 1
	if not crop and not outline then
		c:image(img, x, y, w, h, { fit = opts.fit, radius = radius, opacity = opacity })
		return
	end
	local clips = 0
	local function clip(path: any)
		if path then
			c:clip(path)
			clips += 1
		end
	end
	local ok, err = pcall(function()
		if outline then
			clip(shape_path(it, m, 0))
		elseif crop then
			clip(ui.path():rect(x, y, w, h, radius))
		end
		if crop then
			local image, shown = Crop.place(w, h, iw :: number, ih :: number, crop, p.mode)
			if not image or not shown then
				return
			end
			if not Crop.covers(shown, w, h) then
				clip(ui.path():rect(x + shown.x, y + shown.y, shown.w, shown.h, 0))
			end
			c:image(img, x + image.x, y + image.y, image.w, image.h, { fit = "fill", opacity = opacity })
		else
			c:image(img, x, y, w, h, { fit = opts.fit, opacity = opacity })
		end
	end)
	for _ = 1, clips do
		c:restore()
	end
	if not ok then
		error(err, 0)
	end
end

return M
