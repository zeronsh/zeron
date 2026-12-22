-- Predictive viewport prefetch in overlay/tab/streaming.luau under a virtual
-- clock: pans and zoom outs fetch what the camera is about to reveal, visible
-- work keeps a slot, speculation is bounded, and reversals or a stop drop
-- guesses that have not started. Run from the checkout root:
--   luau design-lab/tests/prefetch_test.luau
local stream = require("../overlay/tab/streaming")

local now = 0
stream.clock = function() return now end
local function state(x)
    return {peek=function() return x end,set=function(v) x=v end}
end
local function pic(key,x,y,w,h)
    return {box={x=x,y=y or 0,w=w or 100,h=h or 100},fill={{src="img:"..key}}}
end
local function has(list,key)
    for _,k in list do if k==key then return true end end
    return false
end

local detach
local function setup(nodes)
    if detach then detach() end
    local ctx = {tasks={},later={},calls={},fetches={}}
    ctx.roots = state({{id="R",nodes=nodes}})
    ctx.view = state({x=0,y=0,zoom=1})
    detach = stream.watch(ctx.roots,ctx.view,state({w=500,h=300}))
    function ctx.flush()
        local steps=0
        while #ctx.tasks>0 do
            steps+=1
            assert(steps<200,"queue failed to settle")
            table.remove(ctx.tasks,1)()
        end
    end
    local ui={
        -- Long timers (a held guess's release) wait for ctx.wait().
        after=function(ms,f) table.insert(if ms>=200 then ctx.later else ctx.tasks,f) end,
        decode_image=function(s)
            return {after=function(_,ok) ok("bitmap:"..s) end}
        end,
    }
    ctx.draw={images={},fetch=function(k,cb)
        table.insert(ctx.calls,k)
        assert(not ctx.fetches[k],"duplicate request "..k)
        ctx.fetches[k]=cb
    end}
    ctx.want=stream.queue(ui,ctx.draw,function() end)
    function ctx.finish(key)
        local cb=assert(ctx.fetches[key],"not requested: "..key)
        ctx.fetches[key]=nil
        cb("ok")
        ctx.flush()
    end
    function ctx.move(t,x,y,zoom)
        now=t
        ctx.view.set({x=x,y=y or 0,zoom=zoom or 1})
        stream.moved()
        ctx.flush()
    end
    function ctx.wait()
        local list=ctx.later
        ctx.later={}
        for _,f in list do f() end
        ctx.flush()
    end
    function ctx.running()
        local n=0
        for _ in ctx.fetches do n+=1 end
        return n
    end
    now=0
    stream.moved(true)
    ctx.flush()
    return ctx
end

local failures,passed=0,0
local function test(name,f)
    local ok,err=pcall(f)
    if ok then passed+=1 else failures+=1 print("FAIL "..name..": "..tostring(err)) end
end

test("a still camera fetches only what is visible", function()
    local c=setup({pic("vis",0),pic("east",700),pic("west",-400)})
    assert(#c.calls==1 and c.calls[1]=="vis")
    c.finish("vis")
    now=5
    stream.moved(true)
    c.flush()
    assert(#c.calls==1,"speculated without motion")
end)

test("a pan fetches ahead, nearest first, within the guess bound", function()
    local c=setup({pic("vis",0),pic("e1",700),pic("e3",920),pic("e2",850),pic("west",-400),pic("far",5000)})
    c.finish("vis")
    c.move(0.05,-50)
    c.move(0.10,-100)
    assert(c.calls[2]=="e1" and c.calls[3]=="e2","order: "..table.concat(c.calls,","))
    assert(c.running()==2 and not c.fetches.e3,"guesses must be bounded at two")
    assert(not has(c.calls,"west") and not has(c.calls,"far"))
    -- A picture that is visible now takes the slot reserved for it.
    -- Pictures are cached per root object, so an edit brings a new root.
    local nodes=table.clone(c.roots.peek()[1].nodes)
    table.insert(nodes,pic("v2",150))
    c.roots.set({{id="R",nodes=nodes}})
    c.move(0.11,-101)
    assert(c.fetches.v2 and c.running()==3,"visible work waited behind guesses")
    -- The camera stops: a guess that never started is dropped.
    now=1
    c.finish("e1")
    c.finish("e2")
    assert(not has(c.calls,"e3"),"a stale guess started after the camera stopped")
    c.finish("v2")
end)

test("a reversal drops guesses for the old direction", function()
    local c=setup({pic("vis",0),pic("a",560),pic("b",620),pic("cc",750),pic("L",-300)})
    c.finish("vis")
    c.move(0.05,-50)
    assert(c.fetches.a and c.fetches.b and not c.fetches.cc and not c.fetches.L)
    c.move(0.10,0)
    c.finish("a")
    assert(c.fetches.L,"the new direction was not fetched ahead")
    c.finish("b")
    c.finish("L")
    assert(not has(c.calls,"cc"),"a guess for the abandoned direction started")
end)

test("a zoom out fetches the rim it is about to reveal", function()
    -- Both sit beyond the 192 px edge ring at zoom 0.6 but inside the sweep.
    local c=setup({pic("vis",200,100,50,50),pic("rim",1050,100),pic("top",200,-449,100,25),pic("far",3000)})
    c.finish("vis")
    -- Zoom out around the view centre (250, 150): x = 250 - 250 z.
    c.move(0.05,250-250*0.8,150-150*0.8,0.8)
    c.move(0.10,250-250*0.6,150-150*0.6,0.6)
    assert(c.fetches.rim and c.fetches.top,"calls: "..table.concat(c.calls,","))
    assert(not has(c.calls,"far"))
end)

test("a zoom in speculates nothing outside the view", function()
    local c=setup({pic("vis",200,100,50,50),pic("rim",1000,100),pic("top",200,-500,100,50)})
    c.finish("vis")
    c.move(0.05,250-250*1.15,150-150*1.15,1.15)
    c.move(0.10,250-250*1.3,150-150*1.3,1.3)
    assert(#c.calls==1,"calls: "..table.concat(c.calls,","))
end)

test("guesses never take the large-image lane", function()
    local big="p1-000000000000000080000"
    local c=setup({pic("vis",0),pic(big,700),pic("small",800)})
    c.finish("vis")
    c.move(0.05,-50)
    c.move(0.10,-100)
    assert(c.fetches.small and not c.fetches[big])
    c.finish("small")
end)

test("board order prefers the root the camera heads for", function()
    if detach then detach() end
    local roots=state({
        {id="A",pending={"p",0,0,100,100}},
        {id="B",pending={"p",900,0,100,100}},
        {id="C",pending={"p",-900,0,100,100}},
    })
    local view=state({x=0,y=0,zoom=1})
    detach=stream.watch(roots,view,state({w=500,h=300}))
    now=10
    stream.moved()
    assert(stream.order(roots,{"C","B"})[1]=="C","still camera must keep the given order")
    now=10.05 view.set({x=-150,y=0,zoom=1}) stream.moved()
    now=10.10 view.set({x=-300,y=0,zoom=1}) stream.moved()
    assert(stream.order(roots,{"C","B"})[1]=="B")
end)

test("without a clock nothing is predicted", function()
    stream.clock=function() return 0 end
    local c=setup({pic("vis",0),pic("e1",800)})
    c.finish("vis")
    c.move(0,-50)
    c.move(0,-100)
    assert(#c.calls==1)
    stream.clock=function() return now end
end)

test("a decoded guess waits for the camera, an ask does not", function()
    local c=setup({pic("vis",0),pic("e1",700),pic("e2",850)})
    c.finish("vis")
    c.move(0.05,-50)
    c.move(0.10,-100)
    assert(c.fetches.e1)
    c.finish("e1")
    assert(c.draw.images.e1==nil,"a guess was shown mid-gesture")
    -- Not fetched twice while it waits.
    c.move(0.11,-101)
    assert(#c.calls==3)
    -- An ask (a thumbnail or export) is shown even while the camera moves.
    c.want("thumb")
    c.flush()
    c.finish("thumb")
    assert(c.draw.images.thumb=="bitmap:ok")
    -- The camera reaches it: it is on screen now and shown at once.
    c.move(0.12,-260)
    assert(c.draw.images.e1=="bitmap:ok","a guess that came on screen still waited")
    c.finish("e2")
    assert(c.draw.images.e2==nil)
    -- The camera stops: the release timer shows what was held.
    now=2
    c.wait()
    assert(c.draw.images.e2=="bitmap:ok","a held guess was never shown")
end)

test("asks never jump ahead of visible pictures", function()
    local c=setup({pic("v1",0),pic("v2",120),pic("v3",240),pic("v4",360)})
    c.want("t1")
    c.want("t2")
    c.flush()
    for _,k in {"v2","v3"} do assert(c.fetches[k],k) end
    assert(not c.fetches.t1 and not c.fetches.t2)
    for _,k in {"v1","v2","v3"} do c.finish(k) end
    assert(c.fetches.v4 and c.fetches.t1 and not c.fetches.t2,"calls: "..table.concat(c.calls,","))
    c.finish("v4")
    assert(c.fetches.t2)
    c.finish("t1")
    c.finish("t2")
end)

if detach then detach() end
print(`prefetch: {passed} passed, {failures} failed`)
if failures>0 then error("prefetch tests failed") end
