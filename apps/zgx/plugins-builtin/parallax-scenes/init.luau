--!strict

local zeron = require("./zeron")("parallax-scenes")
local scenes = require("./scenes")
local motion = require("@ds/motion") :: any

local chosen = zeron.setting("scene")
local parallax = zeron.setting("parallax")

local STEP_X, STEP_Y = 14, 9
local REACH = { off = 0, subtle = 0.5, normal = 1, deep = 1.8 } :: { [string]: number }
local SPRING = { stiffness = 140, damping = 20 }

local last: string? = nil

local function Scene(scene: scenes.Scene, reach: number, pointer: () -> any): Node
	local function axis(name: string): State<number>
		return ui.computed(function(): number
			local p = pointer()
			local v = if type(p) == "table" then p[name] else nil
			return if type(v) == "number" then v else 0.5
		end)
	end
	local px, py = axis("x"), axis("y")
	local deepest = #scene.layers - 1
	local over_x, over_y = math.ceil(deepest * STEP_X * reach), math.ceil(deepest * STEP_Y * reach)
	local layers: { Node } = {}
	for i, layer in scene.layers do
		local d = (i - 1) * reach
		table.insert(
			layers,
			ui.div {
				absolute = true,
				left = -over_x,
				right = -over_x,
				top = -over_y,
				bottom = -over_y,
				x = if d > 0 then ui.spring(px, { from = d * STEP_X, to = -d * STEP_X, stiffness = SPRING.stiffness, damping = SPRING.damping }) else nil,
				y = if d > 0 then ui.spring(py, { from = d * STEP_Y, to = -d * STEP_Y, stiffness = SPRING.stiffness, damping = SPRING.damping }) else nil,
				ui.image { src = scenes.src(scene, layer), w_full = true, h_full = true, fit = "cover", aria_hidden = true },
			}
		)
	end
	return ui.div {
		id = "parallax-scene",
		class = `scene-{scene.slug}`,
		w_full = true,
		h_full = true,
		relative = true,
		overflow = "hidden",
		role = "img",
		label = zeron.s(`scene.{(string.gsub(scene.slug, "-", "_"))}`),
		table.unpack(layers),
	}
end

zeron.place {
	at = "#new-chat-background",
	fill = true,
	replace = function(): Node
		local pointer = zeron.live("pointer")
		return ui.presence(function(): string
			local reach = if motion.reduced() then 0 else (REACH[parallax:get()] or 1)
			return `{chosen:get()}|{reach}`
		end, function(key: string): Node
			local slug, reach = string.match(key, "^(.-)|(.*)$")
			local scene = scenes.find(slug or "")
			if slug == "shuffle" or not scene then
				scene = scenes.random(last)
			end
			local s = scene :: scenes.Scene
			last = s.slug
			return Scene(s, tonumber(reach) or 1, pointer)
		end, { w_full = true, h_full = true })
	end,
}
