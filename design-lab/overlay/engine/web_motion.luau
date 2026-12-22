--!nonstrict
-- Website motion (lane 23, audit 167): a Design's keyframe timeline
-- (tab/timeline.luau, v = 1) as CSS for an exported page, so the motion
-- the board plays keeps playing in a browser without a runtime.
--
-- Each animated property is its own animation on a registered custom
-- property (`--zm-x` and so on), so tracks whose keys fall at different
-- times and with different eases stay exact. The element composes them with
-- the individual transform properties (`translate`, `rotate`, `scale`),
-- which apply before any `transform` the export already wrote, about the
-- element's centre, and opacity times the layer's own.
--
-- Options:
--   trigger    "load" (default) plays on load; "view" holds each element
--              until its section scrolls into view (IntersectionObserver).
--   stagger    ms added per animated element in page order (0..2000).
--   responsive scale each exported frame down to the viewport width
--              (`zoom`), motion distances with it.
--   loop       override the timeline's loop (nil keeps it).
-- Reduced motion turns every animation off.
--
-- Pure: `M.css(timeline, ids, opts)` gives { css, js, used, skipped }.
local M = {}

M.PROPS = { "x", "y", "rotate", "scale", "opacity" }
M.REST = { x = 0, y = 0, rotate = 0, scale = 1, opacity = 1 }
M.VAR = { x = "--zm-x", y = "--zm-y", rotate = "--zm-r", scale = "--zm-s", opacity = "--zm-o" }
M.SYNTAX = { x = "<length>", y = "<length>", rotate = "<angle>", scale = "<number>", opacity = "<number>" }
M.BEZIER = {
	linear = "linear",
	ease = "cubic-bezier(0.25, 0.1, 0.25, 1)",
	["in"] = "cubic-bezier(0.42, 0, 1, 1)",
	out = "cubic-bezier(0, 0, 0.58, 1)",
	inOut = "cubic-bezier(0.42, 0, 0.58, 1)",
	back = "cubic-bezier(0.34, 1.56, 0.64, 1)",
	step = "steps(1, end)",
}
M.MAX_STAGGER = 2000

local function num(n: number): string
	if n ~= n or n == math.huge or n == -math.huge then
		return "0"
	end
	local r = math.floor(n * 1000 + 0.5) / 1000
	if r == math.floor(r) then
		return string.format("%d", r)
	end
	local s = string.format("%.3f", r)
	s = string.gsub(s, "0+$", "")
	return (string.gsub(s, "%.$", ""))
end

local function unit(prop: string, v: number): string
	if prop == "x" or prop == "y" then
		return num(v) .. "px"
	elseif prop == "rotate" then
		return num(v) .. "deg"
	end
	return num(v)
end

function M.ease(e: any): string
	if type(e) == "table" and #e == 4 then
		for _, v in e do
			if type(v) ~= "number" then
				return M.BEZIER.linear
			end
		end
		return `cubic-bezier({num(math.clamp(e[1], 0, 1))}, {num(e[2])}, {num(math.clamp(e[3], 0, 1))}, {num(e[4])})`
	end
	return M.BEZIER[e] or M.BEZIER.linear
end

-- A class-safe name from a layer id.
function M.ident(id: string): string
	return (string.gsub(id, "[^%w%-_]", "-"))
end

local function attr(s: string): string
	return (string.gsub(s, "[\\\"]", "\\%0"))
end

-- The keys of one property, sorted, inside 0..duration.
local function keys_of(list: any, duration: number): { any }
	local out = {}
	if type(list) ~= "table" then
		return out
	end
	for _, k in list do
		if type(k) == "table" and type(k.t) == "number" and type(k.v) == "number" and k.v == k.v then
			table.insert(out, { t = math.clamp(k.t, 0, duration), v = k.v, ease = k.ease })
		end
	end
	table.sort(out, function(a, b)
		return a.t < b.t
	end)
	return out
end

-- @keyframes for one property: a key at each key time, holding the first
-- value before it and the last after (the board's rule).
function M.keyframes(name: string, prop: string, keys: { any }, duration: number): string
	local var = M.VAR[prop]
	local lines = { `@keyframes {name} \{` }
	local function frame(pct: number, v: number, ease: any?)
		local timing = if ease ~= nil then ` animation-timing-function: {M.ease(ease)};` else ""
		table.insert(lines, `  {num(pct)}% \{ {var}: {unit(prop, v)};{timing} }`)
	end
	if keys[1].t > 0 then
		frame(0, keys[1].v, "linear")
	end
	for i, k in keys do
		local last = i == #keys
		frame(k.t / duration * 100, k.v, if last then nil else (k.ease or "linear"))
	end
	if keys[#keys].t < duration then
		frame(100, keys[#keys].v, nil)
	end
	table.insert(lines, "}")
	return table.concat(lines, "\n")
end

-- `timeline`: the decoded v1 document. `ids`: the layer ids in the page, in
-- page order (only those animate). `own_opacity[id]`: the layer's opacity.
function M.css(timeline: any, ids: { string }, opts: any?, own_opacity: { [string]: number }?): any
	local o = opts or {}
	local result = { css = "", js = "", used = {}, skipped = {} }
	if type(timeline) ~= "table" or type(timeline.tracks) ~= "table" then
		return result
	end
	local duration = if type(timeline.duration) == "number" then math.clamp(timeline.duration, 100, 60000) else 1200
	local loop = if o.loop ~= nil then o.loop == true else timeline.loop == true
	local stagger = math.clamp(if type(o.stagger) == "number" and o.stagger == o.stagger then o.stagger else 0, 0, M.MAX_STAGGER)
	local view = o.trigger == "view"
	local present = {}
	for _, id in ids do
		present[id] = true
	end
	local track_ids = {}
	for id in timeline.tracks do
		if type(id) == "string" then
			table.insert(track_ids, id)
		end
	end
	table.sort(track_ids)
	-- (tracks with keys whose layer isn't in this page: said, not drawn)
	for _, id in track_ids do
		local track = timeline.tracks[id]
		local keyed = false
		if type(track) == "table" then
			for _, prop in M.PROPS do
				if #keys_of(track[prop], duration) > 0 then
					keyed = true
				end
			end
		end
		if keyed and not present[id] then
			table.insert(result.skipped, id)
		end
	end
	local rules = {}
	local registered = {}
	local index = 0
	for _, id in ids do
		local track = timeline.tracks[id]
		if type(track) ~= "table" then
			continue
		end
		local anims, any = {}, false
		local base = "zm-" .. M.ident(id)
		local delay = index * stagger
		for _, prop in M.PROPS do
			local keys = keys_of(track[prop], duration)
			if #keys > 0 then
				any = true
				registered[prop] = true
				local name = `{base}-{prop}`
				table.insert(rules, M.keyframes(name, prop, keys, duration))
				table.insert(anims, `{name} {num(duration)}ms linear {num(delay)}ms {if loop then "infinite" else "1"} both`)
			end
		end
		if not any then
			continue
		end
		index += 1
		table.insert(result.used, id)
		local own = own_opacity and own_opacity[id]
		local opacity = if type(own) == "number" and own < 1 then `calc({num(math.clamp(own, 0, 1))} * var(--zm-o, 1))` else "var(--zm-o, 1)"
		local rule = {
			`[data-id="{attr(id)}"] \{`,
			"  translate: var(--zm-x, 0px) var(--zm-y, 0px);",
			"  rotate: var(--zm-r, 0deg);",
			"  scale: var(--zm-s, 1);",
			`  opacity: {opacity};`,
			`  animation: {table.concat(anims, ", ")};`,
		}
		if view then
			table.insert(rule, "  animation-play-state: paused;")
		end
		table.insert(rule, "}")
		table.insert(rules, table.concat(rule, "\n"))
	end
	if #result.used == 0 then
		return result
	end
	local head = {}
	for _, prop in M.PROPS do
		if registered[prop] then
			table.insert(head, `@property {M.VAR[prop]} \{ syntax: "{M.SYNTAX[prop]}"; inherits: false; initial-value: {unit(prop, M.REST[prop])}; }`)
		end
	end
	local view_rule = if view then '\n[data-zm-run] [data-id], [data-id][data-zm-run] { animation-play-state: running; }' else ""
	local reduced = "@media (prefers-reduced-motion: reduce) {\n  [data-id] { animation: none !important; }\n}"
	result.css = table.concat(head, "\n") .. "\n" .. table.concat(rules, "\n") .. view_rule .. "\n" .. reduced .. "\n"
	if view then
		result.js = table.concat({
			"(function () {",
			"  var roots = document.querySelectorAll('[data-zm-root]');",
			"  function run(el) { el.setAttribute('data-zm-run', ''); }",
			"  if (!('IntersectionObserver' in window)) { roots.forEach(run); return; }",
			"  var io = new IntersectionObserver(function (entries) {",
			"    entries.forEach(function (e) { if (e.isIntersecting) { run(e.target); io.unobserve(e.target); } });",
			"  }, { threshold: 0.2 });",
			"  roots.forEach(function (el) { io.observe(el); });",
			"})();",
		}, "\n")
	end
	return result
end

-- The responsive script: each exported frame (`data-zm-root`, its designed
-- width in `data-zm-w`) zoomed down to fit the viewport, never up.
M.RESPONSIVE_JS = table.concat({
	"(function () {",
	"  function fit() {",
	"    var vw = document.documentElement.clientWidth;",
	"    document.querySelectorAll('[data-zm-root]').forEach(function (el) {",
	"      var w = parseFloat(el.getAttribute('data-zm-w')) || el.offsetWidth;",
	"      var cs = getComputedStyle(el.parentElement || document.body);",
	"      var pad = (parseFloat(cs.paddingLeft) || 0) + (parseFloat(cs.paddingRight) || 0);",
	"      var z = Math.min(1, Math.max(0.1, (vw - pad) / w));",
	"      el.style.zoom = z < 0.999 ? String(z) : '';",
	"    });",
	"  }",
	"  window.addEventListener('resize', fit);",
	"  fit();",
	"})();",
}, "\n")

return M
