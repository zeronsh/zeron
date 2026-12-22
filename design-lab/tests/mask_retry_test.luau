--!nonstrict
-- A foil's mask the service can't make yet (tab/gpu.luau, tab/motion.luau `mask`): asked for again after growing
-- pauses until it comes or the board goes, said once, and the board's parts mounted again only when it has come.
--   T=build/design-lab/tab; luau design-lab/tests/mask_retry_test.luau -a "$(cat $T/gpu.luau)" "$(cat $T/motion.luau)"
local gpu_src, motion_src = ...
assert(gpu_src and motion_src, "pass tab/gpu.luau and tab/motion.luau")
local tab = "../build/design-lab/tab/"

local checks, failed = 0, 0
local function ok(cond, what)
	checks += 1
	if not cond then
		failed += 1
		print("FAIL " .. what)
	end
end

-- A board with one foil, its timers moved on by hand. `answer(n)`: what the service says to try n (nil: it fails,
-- "never": no answer at all).
local function board(answer)
	local b = { now = 0, calls = {}, texts = {}, said = {}, keys = 0, timers = {}, cleanup = {} }
	local function state(x)
		return { peek = function() return x end, get = function() return x end, set = function(_, v) x = v end }
	end
	local named = {}
	local ui
	ui = {
		state = function(k, x) named[k] = named[k] or state(x) return named[k] end,
		use_state = state,
		shader = function() return {} end,
		layer_shader = function() return {} end,
		now = function() return b.now end,
		on_cleanup = function(f) table.insert(b.cleanup, f) end,
		after = function(ms, f) table.insert(b.timers, { at = b.now + ms, f = f }) end,
		decode_image = function(png) return { after = function(_, good) good({ w = 10, h = 10, png = png }) end } end,
		presence = function(get, build)
			local last
			return function()
				local k = get()
				if k ~= last then b.keys += 1 last = k end
				return build(k)
			end
		end,
		div = function(x) return x end,
		image = function(x) return x end,
		canvas = function(x) return x end,
	}
	function b.pass(ms)
		local to = b.now + ms
		while true do
			local at
			for i, t in b.timers do if t.at <= to and (not at or t.at < b.timers[at].at) then at = i end end
			if not at then break end
			local t = table.remove(b.timers, at)
			b.now = math.max(b.now, t.at)
			t.f()
			b.render()
		end
		b.now = to
	end
	local function load(src, requires)
		local f = assert(loadstring(src))
		setfenv(f, setmetatable({
			ui = ui,
			print = function(...)
				local t = {}
				for i, v in { ... } do t[i] = tostring(v) end
				table.insert(b.said, table.concat(t, " "))
			end,
			require = function(id)
				local r = requires and requires[id]
				return if r ~= nil then r else require(tab .. id:sub(3))
			end,
		}, { __index = getfenv() }))
		return f()
	end
	local motion = load(motion_src)
	motion.use({
		ui = ui,
		window = function() return { shown = true, active = true } end,
		service = function()
			return { call = function(_, name, args)
				assert(name == "live_frame")
				table.insert(b.texts, args.text or "")
				table.insert(b.calls, b.now)
				local r = answer(#b.calls)
				return { after = function(_, good, bad)
					if r == "never" then return end
					ui.after(5, function() if r then good(r) else bad("renderer not ready") end end)
				end }
			end }
		end,
	})
	local timeline = require(tab .. "timeline")
	timeline.use({ ui = ui })
	local draw = { listeners = {}, images = {}, draw_root = function() end }
	local G = load(gpu_src, { ["./pointer"] = { ui = ui }, ["./motion"] = motion, ["./timeline"] = timeline, ["./draw"] = draw, ["./backdrop"] = function() end })
	local box = { x = 0, y = 0, w = 100, h = 100 }
	local root = { id = "r", nodes = { { id = "a", box = box, fill = { { live = "shader/chrome-pro" } } } } }
	local roots = state({ root })
	roots.rev, roots.items = 1, state({ {} })
	function roots.full() return root end
	local active = {}
	local node = G.board({ id = "b", view = state({ x = 0, y = 0, zoom = 1 }) }, roots, active, "d")
	function b.render() b.shown = node() return b.shown end
	function b.foil() return active["shader/chrome-pro"] == true and #b.shown == 3 end
	function b.close() for _, f in b.cleanup do f() end end
	-- the root after an edit: its one layer filled with `live` (nil: with a plain colour)
	function b.edit(live)
		local it = table.clone(root.nodes[1])
		it.fill = { if live then { live = live } else { k = "solid", color = "#ffffff" } }
		root = { id = "r", nodes = { it } }
		roots:set({ root })
		roots.rev += 1
		b.render()
	end
	b.render()
	return b
end
local png = { base64 = "png", contour = true }

do -- fails twice, then answers
	local b = board(function(n) return if n < 3 then nil else png end)
	b.pass(50)
	ok(#b.calls == 1 and not b.foil(), "asked once, nothing to show yet")
	ok(b.keys == 1, "a failed try doesn't mount the board again")
	b.pass(120000)
	ok(#b.calls == 3, `asked until it came, and not after: {#b.calls} times`)
	ok(b.foil(), "the foil is drawn once its mask has come")
	ok(b.keys == 2, `mounted again once, for the mask that came: {b.keys - 1}`)
	ok(#b.said == 1, `said once: {#b.said}`)
	ok(#b.calls == 3 and b.calls[3] - b.calls[2] > b.calls[2] - b.calls[1], "each pause longer than the one before")
end
do -- fails every time
	local b = board(function() return nil end)
	b.pass(3600000)
	ok(#b.calls > 5, `still asking after an hour: {#b.calls} times`)
	ok(#b.calls < 100, `and not often: {#b.calls} times`)
	ok(b.keys == 1 and not b.foil(), "the board was never mounted again for it")
	ok(#b.said == 1, `said once: {#b.said}`)
end
do -- no answer at all (the call's own time limit is the service's): nothing piles up
	local b = board(function() return "never" end)
	b.pass(3600000)
	ok(#b.calls == 1 and b.keys == 1, "one call on its way, no second beside it")
end
do -- closed in a pause
	local b = board(function() return nil end)
	b.pass(50)
	local n = #b.calls
	b.close()
	b.pass(3600000)
	ok(#b.calls == n, "a board that is gone asks no more")
end
do -- closed while the answer is on its way
	local b = board(function(n) return if n < 2 then nil else png end)
	b.pass(50)
	while #b.calls < 2 and b.now < 600000 do b.pass(1) end
	b.close()
	b.pass(600000)
	ok(b.keys == 1, "an answer for a board that is gone changes nothing")
end
local GLYPH = "glyph/shader/chrome-pro\n%s\n{}"
do -- the foil is taken off while its mask fails, then put back
	local b = board(function() return nil end)
	b.pass(50)
	b.edit(nil)
	b.pass(3600000)
	ok(#b.calls == 1, `a mask no layer uses is asked for no more: {#b.calls} times`)
	b.edit("shader/chrome-pro")
	b.pass(50)
	ok(#b.calls == 2, `and asked for at once when one does again: {#b.calls} times`)
end
do -- its words change while the mask fails: the old words' is dropped, the new words' goes on
	local b = board(function() return nil end)
	b.edit(GLYPH:format("Old"))
	b.pass(50)
	local n = #b.texts
	b.edit(GLYPH:format("New"))
	b.pass(3600000)
	local old, new = 0, 0
	for i = n + 1, #b.texts do if b.texts[i] == "Old" then old += 1 elseif b.texts[i] == "New" then new += 1 end end
	ok(old == 0 and new > 5, `the old words' mask no more, the new words' still: {old}, {new}`)
end
do -- a mask that comes after its layer went: kept for later, the board not mounted again for it
	local b = board(function() return png end)
	b.pass(2)
	b.edit(nil)
	local keys = b.keys
	b.pass(1000)
	ok(#b.calls == 1 and b.keys == keys, `a mask nothing uses doesn't mount the board again: {b.keys - keys}`)
	b.edit("shader/chrome-pro")
	ok(b.foil() and #b.calls == 1, "and is there when the layer is back")
end
print(`{checks - failed} passed, {failed} failed`)
if failed > 0 then error("mask_retry_test failed", 0) end
