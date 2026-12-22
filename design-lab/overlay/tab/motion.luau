--!nonstrict
-- Live shader fills on the board: a `lab:shader/…` or `lab:preset/…` fill
-- (engine/scene.luau gives its paint `live = "shader/…"`) is drawn from
-- frames the local renderer makes, while its root shows on a mounted canvas
-- in a shown window. Frames are transient: decoded Bitmaps here, never the
-- Design (no edit, no stored picture). Without frames the poster shows.
--
--   - a lone visible shader asks DEPTH frames ahead (the renderer draws the
--     next while this one decodes) up to FPS; several share MAX_INFLIGHT
--     requests round robin at MULTI_FPS each, so every one moves;
--   - SLOW_FPS behind other windows, DRAG_FPS while the camera moves, none
--     while hidden; nothing off screen, nothing unmounted;
--   - a stream whose frames the board stops drawing (a tab in the
--     background) drops to one frame per PROBE_MS until it is drawn again;
--   - failures are told apart: an unplayable shader stops until Play (or an
--     edit), a missing renderer is looked for every RETRY_MS, a busy or slow
--     one is asked again soon. `M.status()` says which, for the top bar;
--   - one shared clock at SPEEDS[x] times real time: Pause freezes every
--     shader on its current frame, a speed change keeps the time continuous.
--
-- tab/draw.luau asks `M.frame(id)` while the board draws (`M.board`), so
-- screenshots, thumbnails and Play keep the stored poster. tab/canvas.luau
-- calls `M.attach` per board; tab/shell.luau shows `M.Toggle`.
--
-- Required by tab/draw.luau, which the service also loads (engine/sim): the
-- top level touches no `ui`, no service and no other module.

local M = {}
M.stills = {} -- populated at assembly from the gallery motion flags

M.FPS = 60 -- a lone shader, in front
M.MULTI_FPS = 30 -- each, while several show
M.SLOW_FPS = 12 -- shown, behind another window
M.DRAG_FPS = 8 -- while the camera moves
M.MAX_INFLIGHT = 3 -- the renderer is one headless page: more only queues
M.DEPTH = 2 -- frames asked ahead with one or two streams
M.TIMEOUT_MS = 4000 -- a frame not back by then is given up
M.WAIT_S = 3 -- the service gives up waiting first (no request outlives us)
M.IDLE_MS = 400 -- while nothing animates: look again (panned in, edited)
M.HIDDEN_MS = 1000 -- while the window is hidden
M.KEEP_MS = 15000 -- an unseen shader's last frame is let go after this
M.UNSEEN_MS = 1500 -- frames not drawn for this long: the board isn't showing them
M.PROBE_MS = 1000 -- then one frame this often, until drawn again
M.STALL_MS = 1500 -- no new frame for this long while playing: catching up
M.RETRY_MS = 2000 -- no renderer: look again this often
M.MARGIN = 64 -- screen points around the view that count as visible
M.KEY = "design-lab.motion.playing"
M.STATUS_KEY = "design-lab.motion.status"
M.SPEED_KEY = "design-lab.motion.speed"
M.SPEEDS = { 1, 2, 4, 8, 0.5 }

M.playing = true
M.speed = 1

-- What the module runs on: the tab's `ui`, the plugin's service and window.
-- Tests replace them with `M.use`.
local env = {}
local function the_ui(): any
	return env.ui or ui
end
local zeron_lib = nil
local function lib(): any
	if not zeron_lib then
		zeron_lib = require("../zeron")("design-lab")
	end
	return zeron_lib
end
local function service(): any
	if env.service then
		return env.service()
	end
	return lib().service()
end
local function window(): any
	if env.window then
		return env.window()
	end
	local ok, w = pcall(function()
		return lib().window(true)
	end)
	return if ok and type(w) == "table" then w else { shown = true, active = true }
end

local canvases = {} -- attached boards: { roots, view, size }
local streams = {} -- live id → stream (see `stream`)
local board_depth = 0
local loop_on, loop_gen, wake_at = false, 0, nil
local seq, bumps, rr = 0, 0, 0
local started, clock, anchor = false, 0, nil -- shader seconds at `anchor` (wall ms; nil: frozen)
local warned = {}
local status = { state = "idle", message = nil }
local states = setmetatable({}, { __mode = "k" }) -- playing, per Toggle
local status_states = setmetatable({}, { __mode = "k" })
local speed_states = setmetatable({}, { __mode = "k" })

local function now(): number
	return the_ui().now()
end

-- Seconds the shaders have run: paused time left out, scaled by the speed.
function M.elapsed(): number
	if not started then
		return 0
	end
	if anchor then
		return math.max(0, clock + (now() - anchor) / 1000 * M.speed)
	end
	return clock
end

-- Which live id a paint url names ("lab:shader/aurora" → "shader/aurora").
-- engine/scene.luau keeps the same rule.
function M.id_of(url: any): string?
	if type(url) ~= "string" or #url > 160 then
		return nil
	end
	return string.match(url, "^lab:(shader/[%w%-_%.]+)$") or string.match(url, "^lab:(preset/[%w%-_%.]+)$")
end

-- Roots ----------------------------------------------------------------------

-- A root's live ids and its bounds on the board, once per root table (a
-- root changes by being replaced).
local infos = setmetatable({}, { __mode = "k" })
local captures = setmetatable({}, {__mode="v"})
local function info(root: any): any
	local got = infos[root]
	if got then
		return got
	end
	local set, list, bounds = {}, {}, {}
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	local sources = {}
    for at, it in (type(root) == "table" and root.nodes) or {} do
        for layer, p in it.fill or {} do
            if p.inputId and p.live then
                local src = {root=table.clone(root), at=at, layer=layer, token=p.inputId}
                sources[p.live],captures[p.live] = src,src
            end
			local id = p.live
            -- A tall screen often spans several viewports. Keep each use
            -- separate so two copies cannot fill the gap between them.
            if type(id) == "string" then
                local boxes = bounds[id] or {}
                bounds[id] = boxes
                local b = it.box
                if it.xf or not b or not b.w or not b.h then
                    boxes.unknown = true
                else
                    table.insert(boxes, { b.x, b.y, b.x+b.w, b.y+b.h })
                end
            end
			if type(id) == "string" and not set[id] then
				set[id] = true
				table.insert(list, id)
			end
		end
		local b = it.box
		if type(b) == "table" and type(b.x) == "number" then
			x0, y0 = math.min(x0, b.x), math.min(y0, b.y)
			x1, y1 = math.max(x1, b.x + (b.w or 0)), math.max(y1, b.y + (b.h or 0))
		end
	end
	got = { set = set, list = list, box = if x0 <= x1 then { x0, y0, x1, y1 } else nil }
	got.sources = sources
    got.bounds = bounds
	infos[root] = got
	return got
end

-- Whether any of `list` (roots) has a live fill.
function M.has_live(list: any): boolean
	for _, r in list or {} do
		if #info(r).list > 0 then
			return true
		end
	end
	return false
end

-- A state's value now (zgx states are userdata, test fakes tables), a
-- function's result, or the value itself.
local function peek(s: any): any
	local t = type(s)
	if t == "function" then
		return s()
	elseif t == "userdata" or t == "table" then
		local ok, v = pcall(function(): any
			return s:peek()
		end)
		if ok then
			return v
		end
	end
	return s
end

-- A table, or a userdata reading as one (a value a state hands out).
local function readable(v: any): boolean
	local t = type(v)
	return t == "table" or t == "userdata"
end

-- Whether a root's bounds meet a board's view (board points; the view maps
-- board → screen as x * zoom + v.x).
local function in_view(cv: any, b: any, overview: boolean?): boolean
	local v, s = peek(cv.view), peek(cv.size)
	if not b or not readable(v) or not readable(s) then
		return false
	end
	local z = tonumber(v.zoom) or 1
	local vx, vy = tonumber(v.x) or 0, tonumber(v.y) or 0
	local sw, sh = tonumber(s.w) or 0, tonumber(s.h) or 0
	if z <= 0 or sw <= 0 or sh <= 0 then
		return false
	end
	-- Below eight display points a streamed repaint costs a whole
	-- screen rebuild for a few pixels. Keep the poster or last frame.
	-- GPU paints bypass this scheduler and keep animating at any zoom.
	if overview and z * math.max(b[3]-b[1], b[4]-b[2]) < 8 then return false end
	local m = M.MARGIN
	local sx0, sy0 = b[1] * z + vx, b[2] * z + vy
	local sx1, sy1 = b[3] * z + vx, b[4] * z + vy
	return sx1 >= -m and sy1 >= -m and sx0 <= sw + m and sy0 <= sh + m
end

local function visible(cv: any, inf: any, id: string): boolean
    if cv.gpu and cv.gpu[id] then return false end
    local boxes = inf.bounds[id]
    -- The drawn position can differ from the stored box during a preview.
    local moving = cv.gpu and cv.gpu.moving
    if boxes.unknown or moving == true or (moving and moving[id]) then return in_view(cv, inf.box) end
    for _, box in boxes do
        if in_view(cv, box, not M.stills[id:match('^[^\n]+')]) then return true end
    end
    return false
end

local function roots_of(cv: any): { any }
	local ok, list = pcall(function(): any
		return cv.roots:peek()
	end)
	return if ok and type(list) == "table" then list else {}
end

-- Live ids shown now, in a stable order.
local function shown(): { string }
	local seen, ids = {}, {}
	for _, cv in canvases do
		if cv.playing and peek(cv.playing) then continue end
		for _, r in roots_of(cv) do
			if cv.roots.opening then break end
			local inf = info(r)
			if #inf.list > 0 then
				for _, id in inf.list do
					if not seen[id] and visible(cv, inf, id) then
						seen[id] = true
						table.insert(ids, id)
					end
				end
			end
		end
	end
	table.sort(ids)
	return ids
end

-- The board items showing `id` draw again: a value of the item changes,
-- not the roots (the panels reading the roots stay as they are).
local function bump(s: any)
	local U = the_ui()
	local id = s.id
	local function run()
		for _, cv in canvases do
			local items = cv.roots.items
			local list = roots_of(cv)
			local shown_items = if items then peek(items) else nil
			for i, r in list do
				local inf = info(r)
				if inf.set[id] and readable(shown_items) and shown_items[i] ~= nil and visible(cv, inf, id) then
					bumps += 1
					local ok, why = pcall(function()
						items:set_key({ i, "motion" }, bumps)
					end)
					if not ok and not warned["\0bump"] then
						warned["\0bump"] = true
						print(`design-lab: live redraw: {tostring(why)}`)
					end
				end
			end
		end
	end
	-- (the first frame not drawn yet: when the board stops drawing them)
	if s.pending == nil then
		s.pending = now()
	end
	if U.batch then
		U.batch(run)
	else
		run()
	end
end

-- Status ---------------------------------------------------------------------

local LOADING = "Starting the shader"
local CATCHING = "The renderer is catching up"
local NO_RENDERER = "Start the local renderer with node design-lab/shaders/worker.cjs"

local function unseen(s: any, t: number): boolean
	if not s.unseen and s.pending and t - s.pending > M.UNSEEN_MS then
		s.unseen = true
	end
	return s.unseen == true
end

-- What the top bar says: playing, paused, loading (no frame yet or none
-- lately), unavailable (no renderer) or invalid (a shader can't play).
local RANK = { playing = 0, loading = 1, unavailable = 2, invalid = 3 }
local function summarize(ids: { string }, t: number): (string, string?)
	if not M.playing then
		return "paused", nil
	end
	local state, message = "playing", nil
	local function worse(st: string, msg: string?)
		if RANK[st] > RANK[state] then
			state, message = st, msg
		end
	end
	for _, id in ids do
		local s = streams[id]
		if s then
			if s.kind == "invalid" then
				worse("invalid", s.message)
			elseif s.kind == "unavailable" then
				worse("unavailable", s.message or NO_RENDERER)
			elseif s.frames == 0 then
				worse("loading", LOADING)
			elseif not s.still and s.got_at and t - s.got_at > M.STALL_MS and not s.unseen then
				worse("loading", CATCHING)
			end
		else
			worse("loading", LOADING)
		end
	end
	if #ids == 0 then
		state = "idle"
	end
	return state, message
end

local function publish(state: string, message: string?)
	if status.state == state and status.message == message then
		return
	end
	status = { state = state, message = message }
	for st in status_states do
		pcall(function()
			st:set(status)
		end)
	end
end

-- Frames ---------------------------------------------------------------------

-- A failed request: `why` is the service's reply ({error, kind}) or a
-- transport or decode error.
local function fail(s: any, why: any)
	local t = now()
	local kind = if type(why) == "table" then why.kind else nil
	local message = if type(why) == "table" then tostring(why.error or "no frame") else tostring(why)
	if kind == "invalid" then
		s.kind, s.message, s.due = "invalid", message, math.huge
	elseif kind == "unavailable" then
		s.kind, s.message, s.due = "unavailable", message, t + M.RETRY_MS
	elseif kind == "superseded" then
		s.due = t
	elseif kind == "busy" or kind == "timeout" then
		s.due = t + (if kind == "busy" then 250 else 100)
	else
		s.errors += 1
		s.due = t + math.min(5000, 250 * 2 ^ s.errors)
		if kind == "failed" and s.errors >= 3 then
			s.kind, s.message, s.due = "invalid", "Unable to play this shader", math.huge
		elseif s.errors >= 4 then
			s.kind, s.message = "unavailable", message
		end
	end
	if (s.kind or s.errors >= 3) and not warned[s.id] then
		warned[s.id] = true
		print(`design-lab: live {s.id:match("^[^\n]+")}: {message}`)
	end
end

-- Leave time for pointer-driven frames. Keep the same shader clock while
-- moving, but decode fewer textures until input settles.
local poke: () -> ()
local movingUntil = 0
function M.interact()
	if loop_on then
        -- A pan may bring a dormant stream into view. Coalesce input
        -- bursts and wake it without waiting for the 400 ms idle poll.
        local t = now()
        if t >= movingUntil and wake_at and wake_at > t+100 then poke() end
        movingUntil = t + 100
	end
end

local function request(s: any, interval: number, t: number)
	local U = the_ui()
	seq += 1
	local mine = seq
	s.req_n += 1
	local n = s.req_n
	s.inflight[mine] = t
	s.busy_n += 1
	s.sent, s.due = t, t + interval
	local function current(): boolean
		return s.inflight[mine] ~= nil and streams[s.id] == s
	end
	local function finish()
		if s.inflight[mine] then
			s.inflight[mine] = nil
			s.busy_n -= 1
		end
	end
	local ok, err = pcall(function()
		local base, mask, values = string.match(s.id, "^([^\n]+)\n([^\n]*)\n(.+)$")
		local args = { id = base or s.id, text = mask, uniforms = values, time = M.elapsed(), wait = M.WAIT_S }
        local src = captures[s.id]
        if src then
            args.id = string.gsub(args.id,"^filter/[^/]+/","")
            args.inputId = src.token
            if not src.sent then args.input = src.png end
        end
		service():call("live_frame", args, { timeout = M.TIMEOUT_MS / 1000 }):after(function(r: any)
			if not current() then
				return
			end
			if type(r) ~= "table" or type(r.base64) ~= "string" or r.base64 == "" then
				finish()
				if src and type(r) == "table" and r.error then src.sent=false end
                fail(s, if type(r) == "table" and r.error then r else "no frame")
				poke()
				return
			end
			if src then src.sent = true end
			local rtt = now() - t
			s.rtt = if s.rtt then s.rtt * 0.7 + rtt * 0.3 else rtt
			U.decode_image(r.base64, true):after(function(bitmap: any)
				if not current() then
					return
				end
				finish()
				s.errors, s.kind, s.message = 0, nil, nil
				-- (asked ahead, frames can land out of order: keep the newest)
				if n > s.shown_n then
					s.shown_n, s.bitmap = n, bitmap
					s.frames += 1
					s.got_at = now()
					bump(s)
				end
				poke()
			end, function(e: any)
				if current() then
					finish()
					fail(s, e)
				end
			end)
		end, function(e: any)
			if current() then
				finish()
				fail(s, e)
				poke()
			end
		end)
	end)
	if not ok then
		finish()
		fail(s, err)
	end
end

local function stream(id: string): any
	local s = streams[id]
	if not s then
		s = {
            still = M.stills[id:match("^[^\n]+")] == true,
			id = id,
			inflight = {}, -- request → when it went
			busy_n = 0,
			sent = 0,
			due = 0,
			bitmap = nil,
			req_n = 0, -- requests made, in order
			shown_n = 0, -- the request whose frame shows
			errors = 0,
			kind = nil, -- "invalid" | "unavailable" while failing
			message = nil,
			used = now(),
			frames = 0,
			drawn = 0,
			got_at = nil,
			pending = nil, -- the first frame bumped but not drawn yet
			unseen = false,
			rtt = nil,
		}
		streams[id] = s
	end
	return s
end

local function let_go(t: number)
	for id, s in streams do
		if s.busy_n == 0 and t - s.used > M.KEEP_MS then
			streams[id] = nil
		end
	end
end

-- The loop -------------------------------------------------------------------

local tick: () -> ()

local function schedule(ms: number)
	loop_gen += 1
	local g = loop_gen
	wake_at = now() + ms
	the_ui().after(ms, function()
		if g == loop_gen and loop_on then
			wake_at = nil
			tick()
		end
	end)
end

local function stop()
	loop_gen += 1
	loop_on = false
	wake_at = nil
end

-- A frame landed or failed: look again now rather than at the next wake.
function poke()
	if loop_on and wake_at and wake_at > now() + 1 then
		schedule(0)
	end
end

function tick()
	local U = the_ui()
	if #canvases == 0 or not M.playing or not U.decode_image then
		stop()
		return
	end
	local t = now()
	-- (a call the transport never answered)
	for _, s in streams do
		for mine, at in s.inflight do
			if t - at > M.TIMEOUT_MS + 500 then
				s.inflight[mine] = nil
				s.busy_n -= 1
				fail(s, "timed out")
			end
		end
	end
	local w = window()
	if w.shown == false then
		schedule(M.HIDDEN_MS)
		return
	end
	local ids = shown()
	if #ids == 0 then
		let_go(t)
		publish(summarize(ids, t))
		schedule(M.IDLE_MS)
		return
	end
	local n = #ids
	local moving = t < movingUntil
	local behind = w.active == false
	local fps = if behind then M.SLOW_FPS elseif moving then M.DRAG_FPS elseif n == 1 then M.FPS else M.MULTI_FPS
	local base = 1000 / fps
	local ahead = if n <= 2 and not moving and not behind then M.DEPTH else 1
	local busy = 0
	for _, s in streams do
		busy += s.busy_n
	end
	local wake = t + M.IDLE_MS
	local last = nil
	for k = 1, n do
		local at = (rr + k - 1) % n + 1
		local s = stream(ids[at])
		s.used = t
        -- A static procedural fill depends only on its variant key. Keep
        -- its decoded bitmap until the last visible use leaves the cache.
        if s.still and s.bitmap then continue end
		local interval, depth = base, ahead
		if unseen(s, t) then
			interval, depth = math.max(base, M.PROBE_MS), 1
		end
		if s.still or s.errors > 0 or s.kind then
			depth = 1
		end
		local src = captures[s.id]
        if s.id:sub(1,4) == "gif/" then
            if t >= s.due then
                local draw = require("./draw")
                local key = s.id:sub(5)
                local bmp = draw.images[key]
                s.due=t+100
                if not bmp then
                    draw.want(key)
                elseif bmp.animation_frame then
                    local bitmap,index,left = bmp:animation_frame(M.elapsed(), s.gifIndex)
                    s.gifIndex, s.got_at = index,t
                    s.due=t+math.max(interval,left*1000/M.speed)
                    if bitmap then
                        s.bitmap=bitmap
                        s.frames+=1
                        bump(s)
                    end
                else
                    s.kind,s.message="invalid","Update Design Lab to play GIFs"
                end
            end
        elseif src and not src.png then
            s.due=t+100
            if not src.busy then
                src.busy=true
                require("./backdrop")(U,src,function(png)
                    src.busy=false
                    src.png=png
                    if not png then s.kind,s.message="invalid","Cannot sample this layer" end
                    poke()
                end)
            end
        elseif busy < M.MAX_INFLIGHT and s.busy_n < depth and t >= s.due then
			request(s, interval, t)
			busy += 1
			last = at
		end
		if s.busy_n < depth then
			wake = math.min(wake, s.due)
		end
		for _, sent_at in s.inflight do
			wake = math.min(wake, sent_at + M.TIMEOUT_MS + 501)
		end
	end
	if last then
		rr = last
	end
	let_go(t)
	publish(summarize(ids, t))
	if loop_on then
		schedule(math.clamp(wake - t, 4, M.IDLE_MS))
	end
end

local function kick()
	if loop_on or #canvases == 0 or not M.playing then
		return
	end
	loop_on = true
	schedule(0)
end

-- API ------------------------------------------------------------------------

-- The frame to draw for `id`, while a board draws; nil: the stored poster.
function M.on_board(): boolean
    return board_depth>0
end

function M.frame(id: string): any
	if board_depth == 0 then
		return nil
	end
	local s = streams[id]
	if not s then
		return nil
	end
	if s.bitmap ~= nil then
		-- (drawn: the board shows this stream)
		s.drawn += 1
		s.pending, s.unseen = nil, false
	end
	return s.bitmap
end

-- Runs a board's drawing (`fn(...)`) with live frames.
function M.board(fn: (...any) -> (), ...: any)
	board_depth += 1
	local ok, err = pcall(fn, ...)
	board_depth -= 1
	if not ok then
		error(err, 0)
	end
end

-- A board shows `cv.roots` (tab/roots.luau) through `cv.view` ({x, y, zoom})
-- in `cv.size` ({w, h}). Returns the function that lets it go (on cleanup).
function M.attach(cv: any): () -> ()
	local entry = { playing=cv.playing, gpu=cv.gpu, roots = cv.roots, view = cv.view, size = cv.size }
	table.insert(canvases, entry)
	if not started then
		started, clock = true, 0
		anchor = if M.playing then now() else nil
	end
	kick()
	return function()
		local i = table.find(canvases, entry)
		if i then
			table.remove(canvases, i)
		end
		if #canvases == 0 then
			stop()
			table.clear(streams)
			publish("idle", nil)
		end
	end
end

-- Asks every shader again now: what failed (a shader that couldn't play, a
-- renderer that wasn't there) is tried afresh.
local function retry()
	for _, s in streams do
		s.due, s.errors, s.kind, s.message = 0, 0, nil, nil
		s.pending, s.unseen = nil, false
	end
	table.clear(warned)
end

function M.set_playing(on: boolean)
	if on == M.playing then
		return
	end
	M.playing = on
	if not on then
		if started then
			clock = M.elapsed()
		end
		anchor = nil
		stop()
		-- (a frame asked for before the pause would move the picture on)
		for _, s in streams do
			table.clear(s.inflight)
			s.busy_n = 0
		end
		publish("paused", nil)
	else
		if started then
			anchor = now()
		end
		retry()
		publish("loading", nil)
		kick()
	end
	for st in states do
		pcall(function()
			st:set(on)
		end)
	end
end

function M.watch(playing,speed)
    states[playing]=true
    speed_states[speed]=true
end

function M.mask(text, glyph, done)
    service():call("live_frame", {id=if glyph then "glyph/shader/chrome-pro" else "shader/chrome-pro",
        text=text,field=true,contour=true,wait=7}, {timeout=8}):after(function(r)
        if not r or not r.base64 then done(nil) return end
        the_ui().decode_image(r.base64):after(function(bitmap)
            done(bitmap, r.contour == true)
        end,function() done(nil) end)
    end,function() done(nil) end)
end

function M.toggle()
	M.set_playing(not M.playing)
end

-- The clock's speed (one of SPEEDS, or any positive number): the shader time
-- carries on from where it is, paused or not.
function M.set_speed(x: number)
	x = tonumber(x) or 1
	if x <= 0 or x ~= x or x == M.speed then
		return
	end
	if anchor then
		clock = M.elapsed()
		anchor = now()
	end
	M.speed = x
	-- (the next frame at the new speed comes at once)
	for _, s in streams do
		if s.kind == nil and s.errors == 0 then
			s.due = 0
		end
	end
	if loop_on then
		poke()
	end
	for st in speed_states do
		pcall(function()
			st:set(x)
		end)
	end
end

-- 1× → 2× → 4× → 8× → 0.5× → 1×.
function M.cycle_speed()
	local i = table.find(M.SPEEDS, M.speed) or 0
	M.set_speed(M.SPEEDS[i % #M.SPEEDS + 1])
end

local function speed_label(x: number): string
	if x == math.floor(x) then
		return `{math.floor(x)}×`
	end
	return `{x}×`
end
M.speed_label = speed_label

-- { state, message }: "idle" (nothing live shows), "playing", "paused",
-- "loading" (no frame yet, or none lately), "unavailable" (no renderer) or
-- "invalid" (a shader can't play: Pause then Play tries again).
function M.status(): any
	return status
end

-- What tests and the status of a board read.
function M.stats(): any
	local list = {}
	for id, s in streams do
		list[id] = {
			frames = s.frames,
			busy = s.busy_n > 0,
			inflight = s.busy_n,
			errors = s.errors,
			bitmap = s.bitmap,
			kind = s.kind,
			message = s.message,
			drawn = s.drawn,
			unseen = s.unseen,
			rtt = s.rtt,
		}
	end
	return {
		streams = list,
		canvases = #canvases,
		looping = loop_on,
		bumps = bumps,
		elapsed = M.elapsed(),
		speed = M.speed,
		status = status,
	}
end

-- Tests: `M.use({ ui, service = fn, window = fn })`, `M.reset()`.
function M.use(e: any)
	env = e or {}
end
function M.reset()
	stop()
	table.clear(canvases)
	table.clear(streams)
	table.clear(warned)
	board_depth, seq, bumps, rr = 0, 0, 0, 0
	movingUntil = 0
	started, clock, anchor = false, 0, nil
	status = { state = "idle", message = nil }
	M.playing = true
	M.speed = 1
end

-- The top bar's controls (32 high, as their neighbours), only while the
-- Design has a live fill: what playback is doing when it isn't simply
-- playing, the speed, and pause or play every shader (Play retries).
local ICONS = {
	on = '<circle cx="12" cy="12" r="9"/><path d="M10 9v6M14 9v6"/>',
	off = '<circle cx="12" cy="12" r="9"/><path d="M10 8.5v7l5.5-3.5z"/>',
}
local WORDS = {
	loading = "Catching up",
	unavailable = "Renderer off",
	invalid = "Can't play",
}

-- The short word for a status, or nil while it plays (or is paused).
function M.status_word(st: any): string?
	if type(st) ~= "table" then
		return nil
	end
	if st.state == "loading" and st.message == LOADING then
		return "Loading"
	end
	return WORDS[st.state]
end

function M.Toggle(L: any, source: any, Kit: any): any
	local U = require("./pointer").ui
	local st = U.state(M.KEY, M.playing)
	states[st] = true
	if st:peek() ~= M.playing then
		st:set(M.playing)
	end
	local stat = U.state(M.STATUS_KEY, status)
	status_states[stat] = true
	stat:set(status)
	local sp = U.state(M.SPEED_KEY, M.speed)
	speed_states[sp] = true
	if sp:peek() ~= M.speed then
		sp:set(M.speed)
	end
	local function tip(label: string): any
		return if Kit and Kit.tip then Kit.tip(L, label) else label
	end
	local function button(which: string): any
		local label = if which == "on" then "Pause shaders" else "Play shaders"
		return U.button {
			id = "motion-toggle",
			label = label,
			tooltip = tip(label),
			tooltip_placement = { side = "bottom", align = "end", offset = 8 },
			w = 32,
			h = 32,
			p = 0,
			rounded = 8,
			border = 0,
			items = "center",
			justify = "center",
			focus = { outline = 0 },
			color = L.muted,
			bg = "#00000000",
			hover = { bg = L.hover },
			on_click = function()
				M.toggle()
			end,
			U.svg {
				code = `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">{ICONS[which]}</svg>`,
				w = 15,
				h = 15,
				tint = "currentColor",
				label = "",
			},
		}
	end
	-- What playback is doing, when it isn't simply playing.
	local function word(w: string): any
		if w == "" then
			return U.div {}
		end
		local s = stat:peek()
		local message = if readable(s) then s.message else nil
		return U.div {
			id = "motion-status",
			px = 6,
			h = 32,
			items = "center",
			tooltip = if type(message) == "string" then tip(message) else nil,
			tooltip_placement = { side = "bottom", align = "end", offset = 8 },
			U.text { w, text_size = 12, color = if w == "Catching up" or w == "Loading" then L.muted else (L.danger or L.muted) },
		}
	end
	local speed_button = U.button {
		id = "motion-speed",
		label = "Shader speed",
		tooltip = tip("Shader speed"),
		tooltip_placement = { side = "bottom", align = "end", offset = 8 },
		min_w = 32,
		h = 32,
		px = 6,
		rounded = 8,
		border = 0,
		items = "center",
		justify = "center",
		focus = { outline = 0 },
		color = L.muted,
		bg = "#00000000",
		hover = { bg = L.hover },
		on_click = function()
			M.cycle_speed()
		end,
		U.text {
			function(): string
				return speed_label(tonumber(sp:get()) or 1)
			end,
			text_size = 12,
			color = L.muted,
		},
	}
	return U.show(function(): boolean
		return M.has_live(source.roots:get())
	end, U.component(function(): any
		return U.row {
			items = "center",
			shrink = 0,
			U.presence(function(): string
				local s = stat:get()
				return (if readable(s) then M.status_word({ state = s.state, message = s.message }) else nil) or ""
			end, word, { direction = "row", items = "center", shrink = 0 }),
			speed_button,
			U.presence(function(): string
				return if st:get() then "on" else "off"
			end, button, { direction = "row", items = "center", shrink = 0 }),
		}
	end))
end

return M
