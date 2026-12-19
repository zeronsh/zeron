local zeron = require("./zeron")("composer-cat")

local GRID_W, GRID_H, PIXEL = 28, 24, 2
local FOOT = 22 * PIXEL
local RIGHT = 84

local BLINK = { { "blink", 140 } }
local FLICK = { { "tail-out", 130 }, { "idle", 90 }, { "tail-over", 130 }, { "idle", 90 }, { "tail-out", 110 } }
local TWITCH = { { "ear", 120 }, { "idle", 80 }, { "ear", 120 } }
local EVERY = {
	{ motion = BLINK, range = { 3.5, 7 } },
	{ motion = FLICK, range = { 7, 12 } },
	{ motion = TWITCH, range = { 10, 18 } },
}

local function reduced(): boolean
	local p = (ui :: any).prefers
	return p ~= nil and p.reduced_motion ~= nil and p.reduced_motion:peek() == true
end

local function within(range: { number }): number
	return (range[1] + math.random() * (range[2] - range[1])) * 1000
end

local LONGEST = 0
for _, each in EVERY do
	LONGEST = math.max(LONGEST, #each.motion)
end
local MOST = #EVERY + LONGEST + 1

local function Cat(): Node
	local frame = ui.use_state("idle")
	local turns: { [number]: (() -> ())? } = {}
	local steps: { () -> () } = {}
	local busy = false
	local gone = false
	local function pending(): number
		local n = #steps
		for i = 1, #EVERY do
			if turns[i] then
				n += 1
			end
		end
		return n
	end
	ui.on_cleanup(function()
		gone = true
		for i = 1, #EVERY do
			local cancel = turns[i]
			if cancel then
				cancel()
			end
		end
		for _, cancel in steps do
			cancel()
		end
	end)
	local function play(motion: { { any } })
		if gone or busy then
			return
		end
		busy = true
		steps = {}
		local at = 0
		for _, step in motion do
			local name, ms = step[1], step[2]
			table.insert(steps, ui.after(at, function()
				frame:set(name)
			end))
			at += ms
		end
		table.insert(steps, ui.after(at, function()
			frame:set("idle")
			busy = false
			steps = {}
		end))
	end
	if not reduced() then
		for i, each in EVERY do
			local function turn()
				turns[i] = nil
				play(each.motion)
				turns[i] = ui.after(within(each.range), turn)
				assert(pending() <= MOST, "composer-cat: timers left pending")
			end
			turns[i] = ui.after(within(each.range), turn)
		end
	end
	return ui.image {
		id = "composer-cat",
		src = function(): string
			return `art/cat-{frame:get()}.png`
		end,
		image_rendering = "pixelated",
		absolute = true,
		right = RIGHT,
		top = -FOOT,
		w = GRID_W * PIXEL,
		h = GRID_H * PIXEL,
		pointer_events = "none",
		aria_hidden = true,
	}
end

zeron.place { at = "#composer-toolbar", before = Cat }
