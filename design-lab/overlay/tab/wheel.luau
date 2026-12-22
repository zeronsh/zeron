-- Keep the wheel's exact destination separate from the last presented frame.
-- Fold a burst into one outstanding callback. Each new notch compounds
-- against the intended camera, including when the cursor changes position,
-- while frames keep moving from the displayed camera. Pinch, small deltas and
-- reduced motion stay direct when nothing is in flight.
--
-- Each frame steps along the similarity between the shown and goal cameras:
-- zoom moves in log space and the pan follows the transform's fixed screen
-- point, so the anchor stays put and equal time gives equal perceived scale
-- change. The step closes a time based share of what remains (exponential
-- approach), so a new notch or a reversal only moves the goal: speed changes
-- with the remaining distance, never restarts, and frame gaps are absorbed by
-- elapsed time. The input frame already moves one ordinary step. A small
-- floor speed ends the tail on time, so the last frame lands on the exact
-- goal with a step no bigger than the ones before it.
--
-- Window hosts use the compositor frame index. On older hosts the fallback
-- ticks run on a 120 Hz grid: each one targets the next refresh slot, steps
-- by whole slots and wakes just past that slot's start. A free running 7 ms
-- timer beat against 8.33 ms refreshes, drawing two cameras into one refresh
-- every few frames and leaving the shown steps uneven.
local TAU = 22
local PERIOD = 1000 / 120
local MARGIN = 1
local INPUT_DT = 6
local LOG_FLOOR = 0.00065 -- log zoom per ms
local PAN_FLOOR = 0.55 -- px per ms

return function(ui, view, present, reduced, lo, hi)
    local goal, shown, slot
    local scheduled = false
    local function cancel()
        goal = nil
    end
    local function step(a)
        local z0, z1 = shown.zoom, goal.zoom
        local k = math.log(z1 / z0)
        if math.abs(k) < 1e-9 then
            return shown.x + (goal.x-shown.x)*a, shown.y + (goal.y-shown.y)*a, z1
        end
        -- Screen point that maps to itself under shown -> goal.
        local dz = z1 - z0
        local px = shown.x + (shown.x-goal.x)/dz*z0
        local py = shown.y + (shown.y-goal.y)/dz*z0
        local r = math.exp(k*a)
        return px + (shown.x-px)*r, py + (shown.y-py)*r, z0*r
    end
    local function tick(frame, interval)
        scheduled = false
        if not goal then return end
        local t = ui.now()
        local s = frame or (math.floor(t / PERIOD) + 1)
        if not frame and slot and s <= slot then
            -- Still inside the slot already drawn: wait for the next one.
            scheduled = true
            ui.after(math.max(MARGIN, slot*PERIOD - t + MARGIN), tick)
            return
        end
        local dt = if slot then (s - slot)*(interval or PERIOD) else (interval or INPUT_DT)
        slot = s
        -- Compare in screen space. A distant world origin otherwise
        -- adds a long deceleration to exactly the same gesture.
        local ratio = goal.zoom / shown.zoom
        local k = math.abs(math.log(ratio))
        local pan = math.max(math.abs(goal.x - shown.x*ratio), math.abs(goal.y - shown.y*ratio))
        local floor = math.min(
            if k > 0 then LOG_FLOOR*dt/k else math.huge,
            if pan > 0 then PAN_FLOOR*dt/pan else math.huge)
        local a = math.max(1 - math.exp(-dt / TAU), floor)
        if a >= 1 then
            local target = goal
            goal = nil
            present(target.x, target.y, target.zoom)
            return
        end
        local x, y, z = step(a)
        shown = {x=x, y=y, zoom=z}
        present(x, y, z)
        scheduled = true
        if ui.next_frame and ui.next_frame(tick) then
            if not frame then slot = nil end
            return
        end
        if frame then
            slot = math.floor(t / PERIOD) + 1
        end
        ui.after(slot*PERIOD - t + MARGIN, tick)
    end
    local function wheel(factor, ax, ay)
        local current = view:peek()
        if not current or factor == 1 then return end
        local base = goal or current
        local z = math.clamp(base.zoom * factor, lo, hi)
        if base.zoom == z then return end
        local ratio = z / base.zoom
        local x, y = ax + (base.x-ax)*ratio, ay + (base.y-ay)*ratio
        if reduced() or (math.abs(factor-1) < 0.06 and not goal) then
            cancel()
            present(x, y, z)
            return
        end
        if not goal then
            shown, slot = current, nil
        end
        goal = {x=x, y=y, zoom=z}
        if not scheduled then tick() end
    end
    return wheel, cancel
end
