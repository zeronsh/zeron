local create = require("../overlay/tab/wheel")
local now, nextTick, nextDelay, reduced = 0, nil, nil, false
local ui = {
    now = function() return now end,
    after = function(ms, f)
        assert(not nextTick and ms > 0)
        nextTick, nextDelay = f, ms
    end,
}
local current = {x=50,y=70,zoom=1}
local frames = {}
local function draw(x,y,z)
    current = {x=x,y=y,zoom=z}
    table.insert(frames, current)
end
local function advance(ms)
    now += ms
    local run = nextTick
    nextTick = nil
    run()
end
local function near(a, b) return math.abs(a-b) < 1e-9 * math.max(1, math.abs(b)) end
local function anchored(ax, ay, wx, wy)
    return near(current.x + current.zoom*wx, ax) and near(current.y + current.zoom*wy, ay)
end
local function run()
    while nextTick do advance(nextDelay) end
end
local wheel,cancel = create(ui, {peek=function() return current end}, draw, function() return reduced end, 0.02,25)

-- The input frame already moves by one ordinary step, not a 32% jump.
wheel(2,150,270)
assert(current.zoom>1 and current.zoom<1.25 and anchored(150,270,100,200))
-- Log scale trajectory: zoom grows monotonically, anchor stays exact, each
-- frame's log step shrinks (ease-out) and the end is exact.
local steps = {}
local prev = current.zoom
table.insert(steps, math.log(prev))
while nextTick do
    advance(nextDelay)
    assert(anchored(150,270,100,200))
    assert(current.zoom >= prev)
    table.insert(steps, math.log(current.zoom/prev))
    prev = current.zoom
end
assert(current.zoom==2 and current.x==-50 and current.y==-130)
assert(#steps >= 10)
for i = 2, #steps-1 do assert(steps[i+1] <= steps[i] + 1e-12) end
for _, s in steps do assert(s <= math.log(2) * 0.25) end

-- A second notch mid flight compounds against the goal (-50,-130,2) and
-- continues from the displayed camera without a jump.
draw(50,70,1)
wheel(2,150,270)
advance(8)
local before = current
wheel(2,10,20)
assert(near(current.zoom, before.zoom))
advance(8)
assert(current.zoom > before.zoom and current.zoom < before.zoom * 1.5)
run()
assert(current.zoom==4 and current.x==-110 and current.y==-280 and not nextTick)

-- Rapid coarse burst: every frame moves forward, no frame outruns the
-- input rate, speed ramps instead of stalling, and the end is exact. Frames
-- step whole 120 Hz slots, so a 16 ms gap shows two (16.67 ms) of motion.
current, frames = {x=0,y=0,zoom=1}, {}
for _ = 1, 6 do
    wheel(1.25,40,30)
    advance(16)
end
run()
assert(near(current.zoom, 1.25^6) and anchored(40,30,40,30))
for i = 2, #frames do
    local s = math.log(frames[i].zoom/frames[i-1].zoom)
    assert(s >= 0 and s <= math.log(1.25)*(2000/120/16)*1.0001)
end

-- Reversal mid flight turns back smoothly from the displayed camera.
current, frames = {x=0,y=0,zoom=1}, {}
wheel(2,0,0)
advance(8); advance(8)
local peak = current.zoom
wheel(0.5,0,0)
assert(current.zoom == peak)
advance(8)
assert(current.zoom < peak and current.zoom > peak/1.3)
run()
assert(current.zoom == 1 and current.x == 0 and not nextTick)

-- Reversal at another cursor compounds against the goal and ends exact.
current = {x=0,y=0,zoom=1}
wheel(2,0,0)
wheel(0.5,100,0)
run()
assert(current.zoom == 1 and current.x == 50 and current.y == 0 and not nextTick)

-- Cancellation keeps whatever the caller drew.
wheel(2,30,45)
cancel()
draw(13,22,1)
advance(40)
assert(current.x==13 and current.zoom==1 and not nextTick)
-- Small deltas (pinch, precise wheels) are direct when idle...
wheel(1.01,0,0)
assert(current.zoom==1.01 and not nextTick)
-- ...and fold into the goal while a notch is in flight, without a jump.
wheel(2,0,0)
local shown = current.zoom
wheel(1.01,0,0)
assert(current.zoom == shown and nextTick)
run()
assert(near(current.zoom, 1.01*2*1.01))
-- The location of a screen in a large document must not change the tail.
local function travel(x)
    current = {x=x,y=-x,zoom=1}
    local start = now
    wheel(1.25,846,448)
    run()
    assert(current.zoom==1.25)
    return now-start
end
assert(travel(0)==travel(-1000000) and travel(0)<=105)
-- Reduced motion is always direct and clamps.
reduced=true
wheel(2,0,0)
wheel(100,12,10)
assert(current.zoom==25 and not nextTick)
wheel(0.0001,12,10)
assert(current.zoom==0.02 and not nextTick)
-- Ticks follow the 120 Hz grid: one camera per refresh slot, steps of whole
-- slots, and an early wake inside a drawn slot waits instead of drawing.
current, frames = {x=0,y=0,zoom=1}, {}
reduced, now = false, 1000
wheel(2,0,0)
local seen = {}
while nextTick do
    assert(nextDelay > 0 and nextDelay <= 1000/120 + 1 + 1e-9)
    advance(nextDelay)
    local s = math.floor(now / (1000/120))
    assert(not seen[s])
    seen[s] = true
end
assert(current.zoom == 2)
current, frames = {x=0,y=0,zoom=1}, {}
now = 2003
wheel(2,0,0)
local n = #frames
advance(1)
assert(#frames == n and nextTick and nextDelay > 1)
run()
assert(current.zoom == 2)

-- Native delivery is independent of timer phase. A late grant catches up
-- by index. A cancelled gesture must not re-arm the window.
do
    local pending
    local native = {
        now = function() return 123456 end,
        next_frame = function(f)
            assert(not pending)
            pending = f
            return true
        end,
        after = function() error("unexpected timer") end,
    }
    current = {x=50,y=70,zoom=1}
    local trigger, stop = create(native,{peek=function() return current end},draw,function() return false end,0.02,25)
    local function grant(i)
        local f = pending
        pending = nil
        f(i, 1000/120)
        assert(anchored(150,270,100,200))
    end
    trigger(2,150,270)
    grant(123)
    local first = current.zoom
    grant(125)
    assert(current.zoom>first)
    for i=126,180 do
        if not pending then break end
        grant(i)
    end
    assert(not pending and current.zoom==2)
    trigger(1.5,150,270)
    local before=current
    stop()
    grant(181)
    assert(not pending and current==before)
end

-- A virtual clock exposes the API but declines the callback.
ui.next_frame = function() return false end
current = {x=50,y=70,zoom=1}
wheel(2,150,270)
assert(nextTick)
run()
assert(anchored(150,270,100,200) and current.zoom == 2)
print("wheel: ok")
