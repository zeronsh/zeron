-- A window-wide scheduler. Shared images have one request, regardless
-- of the number of screens and open panes using them.
local M = {}
local views = {}
local assets = setmetatable({}, {__mode="k"})
local wake
local dormant=false
function M.watch(roots,view,size)
    local target = {roots=roots,view=view,size=size}
    views[target] = true
    return function() views[target] = nil end
end
local function camera(target)
    local v,s = target.view:peek(),target.size:peek()
    if not v or not s or s.w<=0 or s.h<=0 or v.zoom<=0 then return nil end
    return {x=v.x, y=v.y, z=v.zoom, w=s.w, h=s.h}
end

-- Prediction. Each view's board-space rect is sampled on camera changes; its
-- edges get a smoothed velocity, so a pan moves all four edges together and a
-- zoom out pushes them apart around whatever anchor the gesture uses.
M.clock = function() return if os.clock then os.clock() else 0 end
local HORIZON = 0.35 -- seconds of travel to fetch ahead of
local STALE = 0.2 -- no camera change for this long: the camera stopped
type Edges = {l: number, t: number, r: number, b: number}
type Sample = Edges & {at: number}
local function rect(v): Sample
    return {l=-v.x/v.z, t=-v.y/v.z, r=(v.w-v.x)/v.z, b=(v.h-v.y)/v.z, at=0}
end
-- A reversal discards the old direction instead of averaging into it.
local function smooth(prev: number, inst: number): number
    return if prev*inst<=0 then inst else prev*0.5+inst*0.5
end
local function sample(target: any, now: number)
    local v = camera(target)
    if not v then
        target.last,target.vel=nil,nil
        return
    end
    local cur: Sample, last: Sample? = rect(v),target.last
    if last and now<=last.at then
        -- Same instant: keep the newest position, keep the old velocity.
        cur.at=last.at
        target.last=cur
        return
    end
    cur.at=now
    target.last=cur
    if not last or now-last.at>STALE then
        target.vel=nil
        return
    end
    local dt = now-last.at
    local old: Edges = target.vel or {l=0,t=0,r=0,b=0}
    target.vel = {
        l=smooth(old.l,(cur.l-last.l)/dt), t=smooth(old.t,(cur.t-last.t)/dt),
        r=smooth(old.r,(cur.r-last.r)/dt), b=smooth(old.b,(cur.b-last.b)/dt),
    }
end
-- The region the camera sweeps over the next HORIZON, current view included,
-- or nil when the camera is still. Travel is capped at one view per edge.
local function ahead(target: any, now: number): (Edges?, number)
    local last: Sample?, vel: Edges? = target.last,target.vel
    if not last or not vel or now-last.at>STALE then return nil,0 end
    local w,h = last.r-last.l,last.b-last.t
    local dl = math.clamp(vel.l*HORIZON,-w,w)
    local dr = math.clamp(vel.r*HORIZON,-w,w)
    local dt = math.clamp(vel.t*HORIZON,-h,h)
    local db = math.clamp(vel.b*HORIZON,-h,h)
    local travel = math.max(math.abs(dl),math.abs(dr),math.abs(dt),math.abs(db))
    if travel<=1e-6*math.max(w,h) then return nil,0 end
    return {
        l=math.min(last.l,last.l+dl), t=math.min(last.t,last.t+dt),
        r=math.max(last.r,last.r+dr), b=math.max(last.b,last.b+db),
    },travel
end
-- Speculative rank (1.5..1.9) for a box the camera is about to reveal,
-- sooner first; nil when it is outside the swept region.
local function predicted(target: any, now: number, x: number, y: number, w: number, h: number): number?
    local s,travel = ahead(target,now)
    if not s or x>s.r or y>s.b or x+w<s.l or y+h<s.t then return nil end
    local c: Sample = target.last
    local d = math.max(0,c.l-(x+w),x-c.r,c.t-(y+h),y-c.b)
    return 1.5+0.4*(1-math.min(1,d/travel))
end

function M.moved(force)
    local now = M.clock()
    for target in views do sample(target,now) end
    if wake and (force or not dormant) then wake() end
end

-- Prefer the part of a large screen under the camera, then the near edge.
local function score(v,x,y,w,h)
    if not v then return 1 end
    local l,t = x*v.z+v.x,y*v.z+v.y
    local r,b = l+w*v.z,t+h*v.z
    local distance = math.max(0,l-v.w,t-v.h,-r,-b)
    if distance>192 then return 0 end
    if distance>0 then return 1 end
    local area = (math.min(v.w,r)-math.max(0,l))*(math.min(v.h,b)-math.max(0,t))
    return 2+math.min(1,area/(v.w*v.h))
end

function M.order(roots, ids)
    local rank = {}
    local now = M.clock()
    for target in views do
        if target.roots~=roots then continue end
        local v = camera(target)
        if not v then continue end
        for _,root in roots:peek() do
            local p = root.pending
            if p then
                local r = score(v,p[2],p[3],p[4],p[5])
                if r<2 then r=math.max(r,predicted(target,now,p[2],p[3],p[4],p[5]) or 0) end
                rank[root.id] = math.max(rank[root.id] or 0,r)
            end
        end
    end
    if not next(rank) then return ids end
    local ordered, original = {}, {}
    for i,id in ids do ordered[i],original[id]=id,i end
    table.sort(ordered,function(a,b)
        local x,y = rank[a] or 1, rank[b] or 1
        if x==y then return original[a]<original[b] end
        return x>y
    end)
    return ordered
end

local function pictures(root)
    if assets[root] then return assets[root] end
    local list = {}
    for _,it in root.nodes or {} do
        for _,p in it.fill or {} do
            local key = type(p.src)=="string" and p.src:match("^img:(.+)$")
            if key and not p.inputId then
                table.insert(list,{key=key,box=if it.xf then nil else it.box})
            end
        end
    end
    assets[root] = list
    return list
end

-- The window and the service share the plugin's own database. Read image
-- payloads without making a second copy through the scene VM. Older hosts
-- and schema mismatches can still use the service.
type Fetch = (string, (string?) -> ()) -> ()
function M.reader(db: any, fallback: Fetch): Fetch
    if not db or not db.query then return fallback end
    return function(key: string, got: (string?) -> ())
        local function retry() fallback(key,got) end
        db.query("SELECT data FROM images WHERE key = ?", {key}):after(function(rows)
            local data=rows and rows[1] and rows[1].data
            if type(data) ~= "string" then
                retry()
                return
            end
            local pad = (4-#data%4)%4
            got(if pad==0 then data else data..string.rep("=",pad))
        end,retry)
    end
end

local function large(key: string)
    -- Images.key encodes the file length in hex after its two hashes.
    return key:sub(1,3)=="p1-" and (tonumber(key:sub(20),16) or 0)>=512*1024
end

-- Visible work may use every slot; speculative work (rank below 2) and asks
-- from outside the board (thumbnails, exports: `want`) never take the last
-- one, so a newly visible picture always starts at once.
local SLOTS, GUESSES = 3, 2
-- An ask from `want` ranks above every guess and below anything on screen.
local ASKED = 1.95
-- Decoded but not yet shown pictures beyond which no more speculation starts.
local HELD = 6
-- Decodes run off the main thread, but a picture's first draw uploads it
-- whole. Decodes that land together are shown a frame at a time, within a
-- budget of pixels that halves when a frame is missed and grows back while
-- frames keep up. Each frame shows at least one, so a burst always drains.
M.budget = {start=2^21, min=2^18, max=2^24, unknown=2^18, share=0.35}
local cpu = if os.clock then os.clock else function() return 0 end
local function pixels(bitmap: any): number
    if bitmap==false then return 0 end
    local t = type(bitmap)
    if t~="table" and t~="userdata" then return M.budget.unknown end
    local ok,w,h = pcall(function() return bitmap.w,bitmap.h end)
    if ok and type(w)=="number" and type(h)=="number" then return math.max(0,w*h) end
    return M.budget.unknown
end
local function moving(now: number): boolean
    for target in views do
        local last = target.last
        if last and target.vel and now-last.at<=STALE then return true end
    end
    return false
end

function M.queue(ui: any, draw: any, done: (string) -> ()): (string) -> ()
    local big=false
    local jobs, running, sequence, scheduled = {},0,0,false
    local guessing=0
    -- Decoded pictures waiting for a frame, and the pacing state.
    local ready = {}
    local budget, interval = M.budget.start, 1000/120
    local framed, timed = false, false -- a frame or a timer pass is pending
    local holding = false -- a timer releases guesses held back mid-gesture
    local last_index, last_spent, last_full, last_at = nil, 0, false, -math.huge
    local function ms_now(): number
        local ok,t = pcall(function() return if ui.now then ui.now() else M.clock()*1000 end)
        return if ok and type(t)=="number" then t else 0
    end
    local function add(key,force)
        if draw.images[key]~=nil then return end
        if not jobs[key] then
            sequence+=1
            jobs[key]={key=key,seq=sequence,tries=0}
        end
        if force then jobs[key].force=true end
    end
    -- Every pending picture's rank (score on screen, else the prediction),
    -- and the pictures in board order, which breaks ties.
    local function ranks(now)
        local out, keys, any = {}, {}, false
        for target in views do
            local v = camera(target)
            if v and not target.last then sample(target,now) end
            for _,root in target.roots:peek() do
                for _,pic in pictures(root) do
                    if draw.images[pic.key]~=nil then continue end
                    any=true
                    local b=pic.box
                    local rank=if b then score(v,b.x,b.y,b.w,b.h) else 1
                    if b and v and rank<2 then
                        rank=math.max(rank,predicted(target,now,b.x,b.y,b.w,b.h) or 0)
                    end
                    local had=out[pic.key]
                    if not had then table.insert(keys,pic.key) end
                    if rank>(had or -1) then out[pic.key]=rank end
                end
            end
        end
        return out, any, keys
    end
    local pump, pass
    local function schedule()
        if scheduled or running>=SLOTS then return end
        scheduled=true
        ui.after(0,function()
            scheduled=false
            pump()
        end)
    end
    -- The next pass: on the host's next frame where it has one, else a timer.
    local function request(wait: number?)
        if framed or timed then return end
        if not wait and ui.next_frame then
            framed=true
            local ok,took=pcall(ui.next_frame,function(index,ms)
                framed=false
                pass(index,ms)
            end)
            if ok and took then return end
            framed=false
            last_index=nil
        end
        timed=true
        ui.after(wait or (if last_full then interval else 0),function()
            timed=false
            pass(nil,nil)
        end)
    end
    local function commit(item)
        local j=item.job
        jobs[j.key]=nil
        draw.images[j.key]=item.bitmap
        done(j.key)
    end
    function pass(index: number?, ms: number?, release: boolean?)
        if type(ms)=="number" and ms>0 then interval=ms end
        if index and last_index and last_spent>0 then
            -- A skipped frame after one that showed pictures: the uploads
            -- (or anything else) missed vsync, so show less per frame.
            if index>last_index+1 then
                budget=math.max(M.budget.min,budget*0.5)
            elseif last_full then
                budget=math.min(M.budget.max,budget*1.25)
            end
        end
        last_index=index
        last_spent,last_full=0,false
        if #ready==0 then return end
        local now = M.clock()
        local still = release or not moving(now)
        if #ready>1 or not still then
            local rank = ranks(now)
            for _,item in ready do
                local j=item.job
                item.rank = if j.force then math.max(rank[j.key] or 0,ASKED) else rank[j.key] or 0
            end
            table.sort(ready,function(a,b)
                return if a.rank==b.rank then a.job.seq<b.job.seq else a.rank>b.rank
            end)
        end
        local started, spent, left, held = cpu(), 0, {}, false
        local cap = interval*M.budget.share/1000
        for i,item in ready do
            -- A guess the camera has not reached waits while it moves: its
            -- upload would land mid-gesture for nothing on screen.
            if not still and item.bitmap and (item.rank or 0)<2 and not item.job.force then
                held=true
                table.insert(left,item)
                continue
            end
            local cost=pixels(item.bitmap)
            if spent>0 and (spent+cost>budget or cpu()-started>cap) then
                last_full=true
                for k=i,#ready do
                    local rest=ready[k]
                    if not table.find(left,rest) then table.insert(left,rest) end
                end
                break
            end
            spent+=math.max(cost,1)
            commit(item)
        end
        ready=left
        last_spent,last_at=spent,ms_now()
        if #ready==0 then return end
        if held and not last_full then
            -- Only held guesses remain: a camera change looks again (pump),
            -- and they are shown regardless once the camera may have stopped.
            if not holding then
                holding=true
                ui.after(STALE*1000+16,function()
                    holding=false
                    pass(nil,nil,true)
                end)
            end
        else
            request()
        end
    end
    local function stage(j,bitmap)
        table.insert(ready,{job=j,bitmap=bitmap})
        -- A lone picture with no pass pending and none this frame: show it
        -- now, so a first draw or a single new picture waits for nothing.
        if #ready==1 and not framed and not timed and not holding
            and (last_spent==0 or ms_now()-last_at>=interval) then
            pass(nil,nil)
        else
            request()
        end
    end
    wake=schedule
    local function launch(j)
        running+=1
        j.guess=j.rank<2 and not j.force
        if j.guess then guessing+=1 end
        j.big=large(j.key)
        if j.big then big=true end
        j.started=true
        j.tries+=1
        local finished=false
        local function finish(bitmap)
            if finished then return end
            finished=true
            running-=1
            if j.guess then guessing-=1 end
            if j.big then big=false end
            if not bitmap and j.tries<3 then
                ui.after(160*j.tries,function()
                    j.started=false
                    schedule()
                end)
            else
                stage(j,bitmap or false)
            end
            schedule()
        end
        local ok=pcall(draw.fetch,j.key,function(b64)
            if finished then return end
            if not b64 or not ui.decode_image then
                finish(nil)
                return
            end
            local started=pcall(function()
                ui.decode_image(b64):after(finish,function() finish(nil) end)
            end)
            if not started then finish(nil) end
        end)
        if not ok then finish(nil) end
    end
    function pump()
        if not draw.fetch then return end
        local now = M.clock()
        local rank, any, keys = ranks(now)
        dormant = not any
        -- A camera change may have brought a held guess on screen.
        if #ready>0 then request() end
        for _,j in jobs do j.rank=nil end
        for _,key in keys do
            local r=rank[key]
            if r==0 then continue end
            add(key,false)
            jobs[key].rank=r
        end
        local pending={}
        for key,j in jobs do
            if j.started then continue end
            if j.force then j.rank=math.max(j.rank or 0,ASKED) end
            if not j.rank then jobs[key]=nil else table.insert(pending,j) end
        end
        table.sort(pending,function(a,b)
            return if a.rank==b.rank then a.seq<b.seq else a.rank>b.rank
        end)
        for _,j in pending do
            if running>=SLOTS then break end
            if j.rank<2 then
                -- Ranks are sorted: nothing visible is left to start.
                if running>=SLOTS-1 then break end
                if not j.force then
                    if j.rank<=1 and running>=1 then break end
                    if guessing>=GUESSES or #ready>=HELD then continue end
                    -- A guess never claims the single large-image lane.
                    if j.rank>1 and large(j.key) then continue end
                end
            end
            if big and large(j.key) then continue end
            launch(j)
        end
    end
    return function(key)
        add(key,true)
        schedule()
    end
end

function M.preview(c,p)
    local x,y,w,h=p[2],p[3],p[4],p[5]
    c:rect(x,y,w,h,p[6])
    for _,a in p[7] do c:rect(x+a[1],y+a[2],a[3],a[4],a[5]) end
    -- Three blocks distinguish a pending frame from an empty design.
    local unit=math.min(w,h)*0.055
    for i=-1,1 do
        c:rect(x+w/2+(i*1.65-0.5)*unit,y+h/2-0.5*unit,unit,unit,"#8a8e9bdd",unit/4)
    end
end

function M.placeholder(c,x,y,w,h,r,fade,opacity,pending)
    if w<=0 or h<=0 or opacity<=0 then return end
    c:rect(x,y,w,h,fade(if pending then "#84899a42" else "#9366494a",opacity),r)
    local unit = math.min(w,h,112)/9
    local cx,cy=x+w/2,y+h/2
    if pending then
        for i=-1,1 do
            c:rect(cx+(i*1.6-0.5)*unit,cy-unit/2,unit,unit,fade("#81899fdd",opacity),unit/2)
        end
    else
        local ink=fade("#e59c5eff",opacity)
        c:rect(cx-unit/2,cy-2*unit,unit,2.5*unit,ink,unit/4)
        c:rect(cx-unit/2,cy+unit,unit,unit,ink,unit/2)
    end
end
return M
