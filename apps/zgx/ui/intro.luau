local PIXEL = 2
local HORIZON = 0.62
local BAND, RAGGED = 0.36, 0.14
type Agent = {
	mark: string,
	x: number,
	y: number,
	s: number,
	rot: number,
	fx: number,
	fy: number,
	d: number,
	dur: number,
	dx: number,
	dy: number,
	wob: number,
}
local AGENTS: { Agent } = {
	{
		mark = "claude-mark",
		x = -0.33,
		y = 0.2,
		s = 96,
		rot = -8,
		fx = -160,
		fy = -60,
		d = 0.38,
		dur = 10.5,
		dx = 4,
		dy = -12,
		wob = -2,
	},
	{
		mark = "openai-mark",
		x = 0.28,
		y = 0.12,
		s = 84,
		rot = 7,
		fx = 140,
		fy = -90,
		d = 0.46,
		dur = 9.2,
		dx = -4,
		dy = -10,
		wob = 2,
	},
	{
		mark = "opencode-mark-dark",
		x = -0.08,
		y = 0.1,
		s = 48,
		rot = 6,
		fx = -30,
		fy = -100,
		d = 0.62,
		dur = 8.5,
		dx = 2,
		dy = -8,
		wob = 3,
	},
	{
		mark = "antigravity-mark",
		x = 0.11,
		y = 0.21,
		s = 56,
		rot = -5,
		fx = 50,
		fy = -80,
		d = 0.58,
		dur = 9.8,
		dx = -2,
		dy = -9,
		wob = -3,
	},
	{
		mark = "devin-mark",
		x = -0.44,
		y = 0.46,
		s = 64,
		rot = 9,
		fx = -200,
		fy = 10,
		d = 0.66,
		dur = 10.1,
		dx = 3,
		dy = -8,
		wob = 2,
	},
	{
		mark = "pi-mark",
		x = 0.21,
		y = 0.71,
		s = 60,
		rot = -7,
		fx = 80,
		fy = 120,
		d = 0.5,
		dur = 8.8,
		dx = -3,
		dy = -10,
		wob = -2,
	},
	{
		mark = "cursor-mark",
		x = 0.41,
		y = 0.4,
		s = 76,
		rot = -5,
		fx = 190,
		fy = -20,
		d = 0.7,
		dur = 7.8,
		dx = -3,
		dy = -11,
		wob = 3,
	},
	{
		mark = "grok-mark",
		x = -0.17,
		y = 0.67,
		s = 68,
		rot = 4,
		fx = -90,
		fy = 110,
		d = 0.54,
		dur = 11.5,
		dx = 3,
		dy = -9,
		wob = -3,
	},
	{
		mark = "hermes-mark",
		x = 0.39,
		y = 0.6,
		s = 52,
		rot = 3,
		fx = 170,
		fy = 90,
		d = 0.74,
		dur = 9.5,
		dx = 2,
		dy = -7,
		wob = 2,
	},
	{
		mark = "muse-mark",
		x = -0.36,
		y = 0.82,
		s = 80,
		rot = -4,
		fx = -140,
		fy = 140,
		d = 0.78,
		dur = 10.8,
		dx = -2,
		dy = -8,
		wob = -2,
	},
	{
		mark = "droid-mark",
		x = 0.04,
		y = 0.84,
		s = 64,
		rot = 6,
		fx = 30,
		fy = 140,
		d = 0.82,
		dur = 9.9,
		dx = 3,
		dy = -9,
		wob = 2,
	},
}

local AGENTS_AT = 4200

local started = false
local leaving = false

require("@ds").setup()
local onboarding = require("@screens/onboarding")
local onboarding_state = require("@screens/onboarding/state")
local signin = require("@screens/onboarding/signin")
require("@screens/onboarding/actions").appearance(onboarding_state.appearance:peek())
local onboarding_w = ui.shared("onboarding.width", 680)
local onboarding_h = ui.shared("onboarding.height", 500)
local onboarding_radius = ui.shared("onboarding.radius", 0)
local prepares_hidden = ui.shared("onboarding.prepare_hidden", false):peek() == true
local onboarding_epoch = ui.shared("onboarding.epoch", 0)
local vw, vh = 0, 0
local scenery = ui.ref()
local frozen = ui.state("frozen", "")
frozen:set("")
local replica = ui.state("replica", false)
replica:set(false)
local handing = ui.state("handing", false)
handing:set(false)
local warm = ui.state("warm", false)
warm:set(false)

local decode = require("@ds").decode


type Rect = { x: number, y: number, w: number, h: number }

local function target(): Rect
	local w = onboarding_w:peek() :: number
	local h = onboarding_h:peek() :: number
	return { x = math.floor((vw - w) / 2), y = math.floor((vh - h) * 0.42), w = w, h = h }
end

local function cover(src: string, id: string?, opacity: number?): Node
	return ui.image {
		id = id,
		class = "scene",
		src = src,
		w_full = true,
		h_full = true,
		fit = "cover",
		characters = PIXEL,
		shader_params = { { 0, BAND, RAGGED, 0 }, { 0, HORIZON - 0.5, 0, 0 } },
		opacity = opacity,
	}
end

local function layer(id: string, opacity: number?, ...: Node): Node
	return ui.overlay {
		id = id,
		opacity = opacity,
		absolute = true,
		left = "-6%",
		right = "-6%",
		top = 0,
		bottom = 0,
		...,
	}
end

local function agent(i: number, a: Agent): Node
	return ui.div {
		id = `agent{i}`,
		class = "agent",
		absolute = true,
		left = `{50 + a.x * 100}%`,
		top = `{a.y * 100}%`,
		w = a.s,
		h = a.s,
		ml = -a.s / 2,
		mt = -a.s / 2,
		opacity = 0,
		ui.column {
			id = `drift{i}`,
			w = a.s,
			h = a.s,
			rounded = a.s * 0.25,
			items = "center",
			justify = "center",
			gradient = { angle = 135, stops = { "#ffffff", "#f6f6f8" } },
			border = 1,
			border_color = "#ffffffcc",
			shadow = { y = 20, blur = 48, color = "#1a0f3a73" },
			inset_shadow = { y = -2, color = "#0000000d" },
			ui.svg {
				src = `assets/icons/{a.mark}.svg`,
				w = a.s * 0.56,
				h = a.s * 0.56,
			},
		},
	}
end

local agents: { Node } = {}
for i, a in AGENTS do
	table.insert(agents, agent(i, a))
end

local playing: { Animation } = {}
local function play(targets: ElementTargets, params: ElementParams): Animation
	local animation = anime.animate(targets, params)
	table.insert(playing, animation)
	return animation
end

local function open(_w: number, _h: number)
	play("#scenery", { opacity = { 0, 1 }, delay = 120, duration = 300, ease = "outQuad" })
	play(".scene", { shaderParam0 = { 0, 0.5 }, duration = 1800, ease = "outCubic" })
	play(".scene", {
		shaderParam0 = 1.3,
		shaderParam5 = 0,
		delay = 1800,
		duration = 2800,
		ease = "inOutCubic",
	})
	play(".scene", {
		shaderParam2 = { RAGGED, RAGGED * 2 },
		delay = 4600,
		duration = 6500,
		alternate = true,
		loop = true,
		ease = "inOutSine",
	})
end

local function timelapse(w: number)
	play("#world", { x = { w * 0.03, -w * 0.03 }, duration = 11000, ease = "outSine" })
	play("#bluehour", { opacity = { 0, 1 }, delay = 1700, duration = 1700, ease = "inOutSine" })
	play("#sunrise", { opacity = { 0, 1 }, delay = 3500, duration = 2000, ease = "inOutSine" })
	play("#clouds-left", {
		x = { -w * 0.16, 0 },
		opacity = { 0, 1 },
		delay = 2400,
		duration = 4200,
		ease = "outCubic",
	})
	play("#clouds-right", {
		x = { w * 0.16, 0 },
		opacity = { 0, 1 },
		delay = 2400,
		duration = 4200,
		ease = "outCubic",
	})
	play("#clouds-mid", {
		x = { w * 0.05, -w * 0.02 },
		opacity = { 0, 1 },
		delay = 3000,
		duration = 8000,
		ease = "outSine",
	})
	local function drift(id: string, from: number, to: number, at: number, period: number)
		play(id, {
			x = { from, to },
			delay = at,
			duration = period,
			alternate = true,
			loop = true,
			ease = "inOutSine",
		})
	end
	drift("#world", -w * 0.03, -w * 0.008, 11000, 15000)
	drift("#clouds-mid", -w * 0.02, w * 0.006, 11000, 12500)
	drift("#clouds-left", 0, w * 0.016, 6600, 9000)
	drift("#clouds-right", 0, -w * 0.013, 6600, 11000)
end

local function rise(_w: number, _h: number)
	for i, a in AGENTS do
		local at = AGENTS_AT + a.d * 1000
		play(`#agent{i}`, {
			opacity = { 0, 1 },
			x = { a.fx, 0 },
			y = { a.fy, 0 },
			rotate = { a.rot + 24, a.rot },
			scale = { 0.6, 1 },
			delay = at,
			duration = 1000,
			ease = "out(4)",
		})
		play(`#drift{i}`, {
			x = { 0, a.dx },
			y = { 0, a.dy },
			rotate = { 0, a.wob },
			delay = at + 1000,
			duration = a.dur * 500,
			alternate = true,
			loop = true,
			ease = "inOutSine",
		})
	end
end

local STAGE_GAP = 20
local prepared = false
local function prepare()
	if not prepared then
		prepared = true
		ui.invoke("prepare", target())
	end
end
local STAGES: { (to: Rect) -> () } = {
	function()
		if prepares_hidden then
			prepare()
		end
	end,
	function()
		replica:set(true)
	end,
	function(to)
		anime.animate("#sheet", { left = to.x, top = to.y, opacity = 1, layerParam0 = -0.5, duration = 0 })
	end,
	function()
		warm:set(true)
	end,
}
local staged = 0
local function stage_next(): boolean
	if staged >= #STAGES then
		return false
	end
	staged += 1
	STAGES[staged](target())
	return true
end
local function stage(after: () -> ())
	if stage_next() then
		ui.after(STAGE_GAP, function()
			stage(after)
		end)
	else
		after()
	end
end
local function stage_now()
	while stage_next() do
	end
end

local function words()
	play(".word", {
		opacity = { 0, 1 },
		y = { 18, 0 },
		blur = { 12, 0 },
		delay = anime.stagger(140, { start = 6300 }),
		duration = 1100,
		ease = "outExpo",
	})
	play("#cta", {
		opacity = { 0, 1 },
		y = { 10, 0 },
		delay = 7400,
		duration = 900,
		ease = "outExpo",
	})
	ui.after(7400, function()
		ui.invoke("interactive")
	end)
	if not prepares_hidden then
		ui.after(8600, prepare)
	end
end

local function start(w: number, h: number)
	stage(function()
		if leaving then
			return
		end
		open(w, h)
		timelapse(w)
		rise(w, h)
		words()
	end)
end

local SCREEN_MS = 1700
local COLLAPSE_AT, COLLAPSE_MS = 80, 1500

local function leave()
	if leaving then
		return
	end
	leaving = true
	for _, animation in playing do
		animation:pause()
	end
	stage_now()
	prepare()
	handing:set(true)
	local to = target()
	local card = signin.card(to.w)
	local ox = (card.x + to.w) / 2 - to.w / 2
	local oy = card.y + card.h / 2 - to.h / 2
	local full = decode.full(ox, oy, to.w, to.h)
	local function radius(): number
		local r = onboarding_radius:peek() :: number
		return if r > 0 then r else 16
	end
	local reach = decode.reach(to, vw, vh)
	local live = scenery:peek()
	local picture = live and live:snapshot(4096)
	local epoch = ui.now()
	onboarding_epoch:set(epoch)
	ui.invoke("reveal", epoch)
	if picture then
		frozen:set(picture)
		ui.after(16, function()
			anime.animate("#frozen", {
				layerParam0 = reach,
				layerParam4 = to.x,
				layerParam5 = to.y,
				layerParam6 = to.w,
				layerParam7 = to.h,
				layerParam8 = radius(),
				duration = 0,
			})
		end)
	end
	ui.after(50, function()
		if picture then
			anime.animate("#frozen", { opacity = 1, duration = 0 })
			anime.animate("#scenery", { opacity = 0, duration = 0 })
			anime.animate("#frozen", { layerParam0 = 0, delay = COLLAPSE_AT, duration = COLLAPSE_MS, ease = "inOutCubic" })
			anime.animate("#frozen", { opacity = 0, delay = COLLAPSE_AT + COLLAPSE_MS, duration = 250, ease = "outQuad" })
		else
			anime.animate("#title, #cta", { opacity = 0, duration = 180, ease = "inQuad" })
			anime.animate("#scenery, #agents", { opacity = 0, duration = 900, ease = "inQuad" })
		end
		anime.animate("#sheet", { layerParam4 = ox, layerParam5 = oy, duration = 0 })
		anime.animate("#sheet", { layerParam0 = { 0, full }, duration = SCREEN_MS, ease = "outQuad" })
		if picture then
			anime.animate("#agents, #title, #cta", { opacity = 0, duration = 0 })
		end
		anime.animate("#sheet", { opacity = 0, delay = SCREEN_MS + 150, duration = 260, ease = "outQuad" })
		ui.after(SCREEN_MS + 450, function()
			ui.invoke("done")
		end)
	end)
end

local function shadowed(props: { [any]: any }): Node
	local shadow = table.clone(props)
	shadow.color = "#2a1250"
	shadow.blur = 10
	shadow.opacity = 0.7
	shadow.absolute = true
	shadow.left = 0
	shadow.top = 2
	return ui.overlay { class = "word", opacity = 0, ui.text(shadow), ui.text(props) }
end

local function word(text: Label, italic: boolean?): Node
	return shadowed {
		text,
		font = "Instrument Serif",
		italic = italic,
		text_size = 80,
		letter_spacing = -1,
		color = "#ffffff",
	}
end

local sheet = ui.column {
	id = "sheet",
	absolute = true,
	left = -100000,
	top = 0,
	pointer_events = "none",
	disabled = function()
		return not handing:get()
	end,
	w = onboarding_w:peek() :: number,
	h = onboarding_h:peek() :: number,
	opacity = 0,
	bg = "$zeron.window",
	rounded = function()
		local r = onboarding_radius:get() :: number
		return if r > 0 then r else 16
	end,
	overflow = "hidden",
	layer_shader = decode.shader,
	layer_params = decode.params,
	ui.presence(function()
		return if replica:get() then "screen" else nil
	end, function()
		return onboarding()
	end, { w_full = true, h_full = true }),
	ui.div {
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		pointer_events = function()
			return if handing:get() then "auto" else "none"
		end,
		on_press = function() end,
		on_hover = function(_inside: boolean) end,
	},
}

local button = ui.div {
	id = "cta",
	opacity = 0,
	require("@ds").Onboarding.WayIn { label = ui.t("intro.get_started") :: any, size = "lg", on_click = leave },
}

return ui.overlay {
	id = "intro",
	w_full = true,
	h_full = true,
	on_key = function(e)
		if e.key == "Escape" then
			leave()
			return true
		end
		return false
	end,
	on_resize = function(s)
		vw, vh = s.w, s.h
		if not started and s.w > 0 and s.h > 0 then
			started = true
			start(s.w, s.h)
		end
	end,
	ui.overlay {
		id = "portal",
		absolute = true,
		left = 0,
		right = 0,
		top = 0,
		bottom = 0,
		ui.overlay {
			id = "scenery",
			ref = scenery,
			opacity = 0,
			absolute = true,
			left = 0,
			right = 0,
			top = 0,
			bottom = 0,
			layer(
				"world",
				nil,
				cover("assets/art/plate-1-night.jpg"),
				cover("assets/art/plate-2-bluehour.jpg", "bluehour", 0),
				cover("assets/art/plate-3-sunrise.jpg", "sunrise", 0)
			),
			layer("clouds-mid", 0, cover("assets/art/clouds-mid.png")),
			layer("clouds-left", 0, cover("assets/art/clouds-left.png")),
			layer("clouds-right", 0, cover("assets/art/clouds-right.png")),
		},
		ui.show(
			function()
				return frozen:get() ~= ""
			end,
			ui.overlay {
				id = "frozen",
				opacity = 0.01,
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				layer_shader = decode.collapse,
				layer_params = decode.collapse_params,
				ui.image { src = frozen, w_full = true, h_full = true, fit = "fill", decode = "sync" },
			}
		),
		sheet,
		ui.overlay { id = "agents", absolute = true, left = 0, right = 0, top = 0, bottom = 0, table.unpack(agents) },
		ui.row {
			absolute = true,
			left = 0,
			right = 0,
			top = "35%",
			justify = "center",
			ui.row {
				id = "title",
				gap = 16,
				word(ui.t("intro.headline.your")),
				word(ui.t("intro.headline.agents")),
				word(ui.t("intro.headline.anywhere"), true),
			},
		},
		ui.column { absolute = true, left = 0, right = 0, top = "48%", items = "center", button },
	},
	ui.show(warm, ui.overlay {
		absolute = true,
		left = 0,
		top = 0,
		w = 2,
		h = 2,
		pointer_events = "none",
		ui.overlay {
			w = 2,
			h = 2,
			layer_shader = decode.collapse,
			layer_params = decode.collapse_params,
			ui.div { w = 2, h = 2, bg = "#00000001" },
		},
		ui.div { absolute = true, w = 2, h = 2, bg = "#00000001", backdrop_blur = "$zeron.scene.pill.blur" },
		ui.div { absolute = true, w = 2, h = 2, blur = 2, opacity = 0.01, ui.div { w = 2, h = 2, bg = "#000000" } },
		ui.div { absolute = true, w = 2, h = 2, bg = "#00000001", shadow = { y = 2, blur = 4, color = "#00000002" } },
	}),
}
