-- Settings → MCP → Computer use: live canvas preview of the agent cursor
-- reflecting theme, motion curve, speed, badges, rotation, halo, and float.

local motion = require("@ds/motion")

local M = {}

export type Props = {
	theme: any,
	overlay: any,
	motion: any,
	timing: any,
	badges: any,
	rotate: any,
	halo: any,
	float: any,
	h: number?,
}

-- Each theme's paint: body, its deep end, rim, glow.
local LOOKS = {
	default = { body = "#2F6BFF", deep = "#1D3FB8", rim = "#FFFFFF", glow = "#2F6BFF" },
	["sh.zeron.cursor.aurora"] = { body = "#3EDAC8", deep = "#8F5DF0", rim = "#FFFFFF", glow = "#4DCFF2" },
}

-- A glide's length in the preview, per speed (ms).
local GLIDE = { snappy = 420, fitts = 650, relaxed = 900, steady = 1100, calm = 1400 }
local DWELL = 650

-- The arrow, its tip at (0, 0), pointing up-left as the system's does.
local ARROW = { { 0, 0 }, { 0, 19 }, { 4.8, 14.6 }, { 8.2, 22 }, { 11.2, 20.7 }, { 7.9, 13.6 }, { 14.2, 13.6 } }
local SCALE = 1.25

local function ease_in_out(p: number): number
	return if p < 0.5 then 4 * p * p * p else 1 - (-2 * p + 2) ^ 3 / 2
end

local function ease_out(p: number): number
	return 1 - (1 - p) ^ 3
end

-- Where the cursor is `p` (0..1) of the way from `a` to `b`, by style.
local function place(style: string, a: { number }, b: { number }, p: number): (number, number)
	local dx, dy = b[1] - a[1], b[2] - a[2]
	local len = math.max(1, math.sqrt(dx * dx + dy * dy))
	-- The perpendicular, for the curved styles' bow.
	local nx, ny = -dy / len, dx / len
	local function bow(q: number, amount: number): (number, number)
		local s = 4 * q * (1 - q) * amount
		return a[1] + dx * q + nx * s, a[2] + dy * q + ny * s
	end
	if style == "classic" then
		local q = ease_in_out(p)
		return a[1] + dx * q, a[2] + dy * q
	elseif style == "spring_settle" then
		-- Past the target, then back, damped.
		local q = 1 - math.exp(-6 * p) * math.cos(9 * p)
		if p >= 1 then
			q = 1
		end
		return a[1] + dx * q, a[2] + dy * q
	elseif style == "magnetic" then
		-- Slow away, pulled in at the end.
		local q = p ^ 2.6
		return bow(q, len * 0.08)
	elseif style == "comet_swoop" then
		return bow(ease_in_out(p), len * 0.32)
	elseif style == "adaptive" then
		return bow(ease_out(p), len * (if len > 120 then 0.16 else 0.06))
	end
	-- signature_arc
	return bow(ease_in_out(p), len * 0.18)
end

local function rotated(points: { { number } }, x: number, y: number, angle: number, scale: number): any
	local c, s = math.cos(angle), math.sin(angle)
	local path = ui.path()
	for i, pt in points do
		local px, py = pt[1] * scale, pt[2] * scale
		local rx, ry = x + px * c - py * s, y + px * s + py * c
		if i == 1 then
			path = path:move(rx, ry)
		else
			path = path:line(rx, ry)
		end
	end
	return path:close()
end

-- The arrow, its tip at (x, y), turned by `angle` (radians).
function M.arrow(c: any, look: any, x: number, y: number, angle: number, scale: number?)
	local k = scale or SCALE
	local outline = rotated(ARROW, x, y, angle, k)
	c:shadow(outline, { y = 1.5, blur = 4, color = "#00000055" })
	c:fill(outline, ui.linear(x, y, x + 14 * k, y + 20 * k, { look.body, look.deep }))
	c:stroke(outline, look.rim, 1.4, { join = "round" })
end

local function halo(c: any, look: any, x: number, y: number, r: number)
	c:circle(x + 5, y + 8, r, ui.radial(x + 5, y + 8, r, { look.glow .. "55", look.glow .. "00" }))
end

-- The cursor's frame at time `t` (ms): where it is, which way it heads,
-- and whether it's clicking (0..1 of the ripple), over targets `stops`.
local function pose(style: string, glide: number, stops: { { number } }, t: number): (number, number, number, number, number)
	local leg = glide + DWELL
	local n = #stops
	local i = math.floor(t / leg) % n
	local into = t % leg
	local a, b = stops[i + 1], stops[(i + 1) % n + 1]
	if into < glide then
		local p = into / glide
		local x, y = place(style, a, b, p)
		local x2, y2 = place(style, a, b, math.min(1, p + 0.04))
		return x, y, x2 - x, y2 - y, -1
	end
	return b[1], b[2], 0, 0, (into - glide) / DWELL
end

function M.Preview(props: Props): Node
	local h = props.h or 150
	local now = ui.state("settings_cursor_preview_t", 0)
	ui.effect(function()
		if motion.reduced() or not props.overlay:get() or ui.window.active:get() == false then
			if motion.reduced() then
				now:set(600)
			end
			return
		end
		local start = ui.now() - now:peek()
		ui.every(33, function()
			now:set(ui.now() - start)
		end)
	end)
	return ui.canvas {
		w_full = true,
		h = h,
		label = function(): string
			return if props.overlay:get() then "Agent cursor preview" else "Agent cursor hidden"
		end,
		draw = function(c: any, w: number, hh: number)
			-- The mock window: a title strip and three buttons to aim at.
			c:rect(0, 0, w, hh, "$surface.sunken", 12)
			c:rect(0, 0, w, 26, "$border.subtle", 0)
			for i = 0, 2 do
				c:circle(14 + i * 14, 13, 4, if i == 0 then "#FF5F57" elseif i == 1 then "#FEBC2E" else "#28C840")
			end
			local stops = {
				{ w * 0.18, hh * 0.52 },
				{ w * 0.62, hh * 0.40 },
				{ w * 0.82, hh * 0.78 },
			}
			for i, s in stops do
				c:rect(s[1] - 34, s[2] - 12, 68, 24, "$surface.raised", 7)
				c:text(if i == 1 then "Open" elseif i == 2 then "Search" else "Send", s[1], s[2], {
					size = 11,
					color = "$text.secondary",
					align = "center",
					baseline = "middle",
				})
			end
			if not props.overlay:get() then
				c:text("Overlay off: the agent still acts, no cursor drawn", w / 2, hh - 14, {
					size = 11,
					color = "$text.tertiary",
					align = "center",
					baseline = "middle",
				})
				return
			end
			local look = LOOKS[props.theme:get()] or LOOKS.default
			local style = props.motion:get()
			local glide = GLIDE[props.timing:get()] or GLIDE.snappy
			local t = now:get()
			local x, y, vx, vy, click = pose(style, glide, stops, t)
			-- Resting, it floats a little (Cursor float).
			if props.float:get() and click >= 0 then
				y += math.sin(t / 380) * 1.6
			end
			-- Tilt by heading.
			local rot = props.rotate:get()
			local angle = 0
			if rot ~= "off" and (vx ~= 0 or vy ~= 0) then
				local most = if rot == "lean" then 0.14 else 0.38
				local speed = math.sqrt(vx * vx + vy * vy)
				angle = math.clamp(vx / math.max(speed, 1) * most, -most, most)
			end
			-- A click: a ring spreading from the tip.
			if click >= 0 and click < 0.6 then
				local q = click / 0.6
				local ring = ui.path():ellipse(x - 6 - 12 * q, y - 6 - 12 * q, 12 + 24 * q, 12 + 24 * q)
				c:stroke(ring, look.glow .. string.format("%02X", math.floor(200 * (1 - q))), 2)
			end
			if props.halo:get() then
				halo(c, look, x, y, 22)
			end
			M.arrow(c, look, x, y, angle)
			-- Its badge, by the tail.
			local badges = props.badges:get()
			if badges ~= "off" then
				local word = if badges == "verbose" then (if click >= 0 then "Zeron · click" else "Zeron · move") else "Zeron"
				local bw = c:measure_text(word, { size = 10, weight = 600 }) + 12
				local bx, by = x + 18, y + 22
				c:rect(bx, by, bw, 17, look.body, 8.5)
				c:text(word, bx + bw / 2, by + 8.5, { size = 10, weight = 600, color = "#FFFFFF", align = "center", baseline = "middle" })
			end
		end,
	}
end

-- A theme as an option card: its arrow at rest, its name, a ring when chosen.
function M.ThemeCard(props: { value: string, label: string, chosen: any, on_pick: (string) -> () }): Node
	local look = LOOKS[props.value] or LOOKS.default
	local function on(): boolean
		return props.chosen:get() == props.value
	end
	local function pick()
		props.on_pick(props.value)
	end
	return ui.column {
		role = "radio",
		checked = on,
		label = props.label,
		focusable = true,
		cursor = "pointer",
		relative = true,
		grow = 1,
		basis = 0,
		p = "$space.2",
		gap = "$space.1",
		items = "center",
		rounded = "$radius.lg",
		border = 1,
		bg = "$zeron.option.bg",
		border_color = "$zeron.option.edge",
		hover = { bg = "$hover" },
		on_click = pick,
		on_key = function(e: any): boolean
			if e.key == " " or e.key == "Enter" then
				pick()
				return true
			end
			return false
		end,
		ui.canvas {
			w = 64,
			h = 48,
			aria_hidden = true,
			draw = function(c: any, w: number, hh: number)
				halo(c, look, w / 2 - 8, hh / 2 - 14, 20)
				M.arrow(c, look, w / 2 - 8, hh / 2 - 14, 0, 1.3)
			end,
		},
		ui.text {
			props.label,
			text_size = "$font.size.sm",
			line_height = "$font.line.sm",
			weight = "$font.weight.medium",
			color = function(): string
				return if on() then "$text.primary" else "$text.secondary"
			end,
		},
		ui.div {
			absolute = true,
			left = -1,
			top = -1,
			right = -1,
			bottom = -1,
			rounded = "$radius.lg",
			border = 2,
			border_color = "$accent",
			pointer_events = "none",
			opacity = function(): number
				return if on() then 1 else 0
			end,
		},
	}
end

return M
