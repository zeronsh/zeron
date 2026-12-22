-- Native previews for recognized the file format generators. Only the digest chooses
-- a renderer. Imported JS is retained as inert source for the return trip.
local Images = require("./images")
local M = {}
local render = {}
local function number(x, default, low, high)
	return math.clamp(if type(x) == "number" and x == x then x else default, low, high)
end

local function dots(w, h, a, color, add)
	local gap = number(a.spacing, 22, 6, 80)
	local size = number(a.maxSize, 9, 1, 40)
	local x, y = w * number(a.focusX, 0.75, 0, 1), h * number(a.focusY, 0.3, 0, 1)
	local power = number(a.falloff, 1.2, 0.2, 4)
	local cols, rows = math.floor(w / gap), math.floor(h / gap)
	if cols * rows > 4096 then
		return false
	end
	local rng = 17
	local function jitter()
		rng = (rng * 1664525 + 1013904223) % 4294967296
		return (rng / 4294967296 - 0.5) * gap * number(a.jitter, 0, 0, 1)
	end
	for i = 0, rows - 1 do
		for j = 0, cols - 1 do
			local cx = w / 2 + (j - (cols - 1) / 2) * gap + jitter()
			local cy = h / 2 + (i - (rows - 1) / 2) * gap + jitter()
			local r = size * math.max(0, 1 - math.sqrt(((cx - x) ^ 2 + (cy - y) ^ 2) / (w * w + h * h)) / 0.6) ^ power
			if r >= 0.6 then
				add({ type = "ellipse", x = cx - r / 2, y = cy - r / 2, width = r, height = r, fill = color })
			end
		end
	end
	return true
end
render["f030cec97d9946a5b1fa8e465e874da1e068d2620c6234cd3125298b84b4214f"] = dots

local function contours(w, h, a, color, add)
	local lines = math.floor(number(a.lines, 18, 3, 60))
	local samples = math.clamp(math.round(w / 14), 24, 256)
	local seed = number(a.seed, 1, -1e8, 1e8)
	local amp = h / (lines + 1) * 1.4 * number(a.relief, 1, 0, 3)
	local detail = number(a.detail, 2, 0.5, 6)
	for i = 1, lines do
		local t = i / (lines + 1)
		local path = {}
		for j = 0, samples do
			local u = j / samples
			local x = u * detail
			local wave = 0.5 * math.sin(x * 2.1 + seed * 1.7 + t * 3)
				+ 0.25 * math.sin(x * 4.7 - seed * 2.3 + t * 5.1)
				+ 0.12 * math.sin(x * 9.3 + seed * 0.9 - t * 2.2)
			table.insert(path, string.format("%s%.1f %.1f", if j == 0 then "M" else "L", w * u, h * t + amp * wave))
		end
		add({
			type = "path",
			x = 0,
			y = 0,
			width = w,
			height = h,
			viewBox = { 0, 0, w, h },
			geometry = table.concat(path),
			stroke = { thickness = number(a.stroke, 1, 0.25, 6), fill = color },
		})
	end
	return true
end
render["30a79bb016128fc34355710cf9c349ee834a72ec8c9080db1455f84bf02a6c7d"] = contours

local function circles(w, h, a, color, add)
	local size = number(a.fontSize, 16, 1, 512)
	local gap = number(a.ringGap, 30, 0, 2048)
	local step = size * 0.55 * number(a.spacing, 1, 0.01, 100)
	local glyphs = {}
	for _, code in utf8.codes(if type(a.text) == "string" then a.text else "HELLO WORLD • ") do
		table.insert(glyphs, utf8.char(code))
		if #glyphs == 2048 then
			break
		end
	end
	for i = 0, math.floor(number(a.circles, 3, 1, 32)) - 1 do
		local radius = math.min(w, h) / 2 - size * 1.5 - i * gap
		if radius < size then
			break
		end
		if a.showCircle ~= false then
			local r = radius + size * 0.75
			local node = { type = "ellipse", x = w / 2 - r, y = h / 2 - r, width = 2 * r, height = 2 * r }
			if a.filled then
				node.fill = color
			else
				node.stroke = { align = "center", thickness = number(a.strokeThickness, 2, 0.01, 512), fill = color }
			end
			add(node)
		end
		if #glyphs == 0 then
			continue
		end
		local count = math.floor(2 * math.pi * radius / step)
		if count > 2048 then
			return false
		end
		for j = 0, count - 1 do
			local angle = j * step / radius
			add({
				type = "text",
				x = w / 2 + radius * math.sin(angle),
				y = h / 2 - radius * math.cos(angle),
				content = glyphs[1 + j % #glyphs],
				fontSize = size,
				fontFamily = if type(a.fontFamily) == "string" then a.fontFamily else "JetBrains Mono",
				fill = color,
				rotation = -math.deg(angle),
			})
		end
	end
	return true
end
render["f01dbc643d13c9a89907ad803cea342d544bbc2a7548d9f0cbb9bb3febeee41c"] = circles

render["30c49d158d25a8b4abfcbf914e33b7bbdc20a4d6d6b351062c623d1f31b9401e"] = function(_, _, _, _, add)
	for i = 0, 6 do
		add({ type = "rectangle", x = 0, y = 7 * i, width = 2, height = 3, fill = "#16151988" })
	end
end

function M.previews(files)
	local known = {}
	for url, text in files do
		if url:match("%.js$") and #text <= 16384 then
			known[url] = render[Images.sha256(text)]
		end
	end
	local budget = 16000
	return function(url, n)
		local f = known[url]
		if not f or budget <= 0 or type(n.width) ~= "number" or type(n.height) ~= "number" then
			return
		end
		local a = if type(n.inputs) == "table" then n.inputs else {}
		local color = if type(a.color) == "string" then a.color elseif f == circles then "#3B82F6" else "#1B1B22"
		local nodes = {}
		local ok = f(number(n.width, 1, 1, 8192), number(n.height, 1, 1, 8192), a, color, function(node)
			assert(#nodes < 4096 and budget > 0, "the file format object preview is too large")
			budget -= 1
			node.locked = true
			table.insert(nodes, node)
		end)
		return if ok ~= false then nodes else nil
	end
end
return M
