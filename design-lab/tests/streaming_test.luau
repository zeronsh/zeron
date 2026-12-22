-- Synthetic camera, asynchronous service and bitmap decoder.
local stream = require("../overlay/tab/streaming")
local overview = require("../overlay/engine/overview")
local function state(x)
    return {peek=function() return x end,set=function(v) x=v end}
end
local small = overview({
    {id="A",width=200,height=100,fill="#303030",children={
        {fill="#abcdef",x=10,y=20,width=50,height=70},
        {fill="#223344",x=290,width=50,height=70},
    }},
    {id="B",x=3000,width=300,height=200},
    {id="auto",width="fill",height=200},
    {id="hidden",width=100,height=200,enabled=false},
})
assert(#small==2 and #small[1][7]==1 and small[1][7][1][5]=="#abcdef")
local function pic(key,x)
    return {box={x=x,y=0,w=100,h=100},fill={{src="img:"..key}}}
end
local roots = state({
    {id="A",pending=small[1],nodes={pic("left",0),pic("left",5),pic("edge",550)}},
    {id="B",pending=small[2],nodes={pic("right",3000)}},
})
local view = state({x=0,y=0,zoom=1})
local detach = stream.watch(roots,view,state({w=500,h=300}))
assert(stream.order(roots,{"B","A"})[1]=="A")
local tasks,calls,fetches,settled={},{},{},{}
local function flush()
    local steps=0
    while #tasks>0 do
        steps+=1
        assert(steps<100,"queue failed to settle")
        table.remove(tasks,1)()
    end
end
local ui={
    after=function(_,f) table.insert(tasks,f) end,
    decode_image=function(s)
        return {after=function(_,ok,fail)
            if s=="corrupt" then fail() else ok("bitmap:"..s) end
        end}
    end,
}
local draw={images={},fetch=function(k,cb)
    table.insert(calls,k)
    assert(not fetches[k],"duplicate request")
    fetches[k]=cb
end}
local want = stream.queue(ui,draw,function(k)
    settled[k]=(settled[k] or 0)+1
end)
local function finish(key,bytes)
    local cb=assert(fetches[key],key)
    fetches[key]=nil
    cb(bytes)
    flush()
end
stream.moved(true)
flush()
assert(#calls==1 and calls[1]=="left")
view.set({x=-3000,y=0,zoom=1})
assert(stream.order(roots,{"A","B"})[1]=="B")
stream.moved()
flush()
assert(#calls==2 and calls[2]=="right")
finish("left","ok")
finish("right","yes")
assert(not fetches.edge and draw.images.right=="bitmap:yes")
-- Exports bypass distance. Their jobs share requests and leave the last slot
-- to whatever comes on screen next.
for _,k in {"edge","edge","a","b","c"} do want(k) end
flush()
assert(#calls==4 and fetches.edge and fetches.a and not fetches.b)
finish("edge","ok")
assert(fetches.b and not fetches.c)
finish("b","valid")
assert(fetches.c)
finish("a","corrupt")
finish("a",nil)
finish("a","corrupt")
assert(settled.a==1 and draw.images.a==false and settled.edge==1)
finish("c","ok")
detach()
local old=#calls
stream.moved(true)
flush()
assert(#calls==old)
print("streaming: priorities, camera changes, coalescing, bounds, export and retry passed")
local a,b="p1-000000000000000080000","p1-aaaa000000000000fff00"
want(a)
want(b)
want("small")
flush()
assert(fetches[a] and not fetches[b] and fetches.small)
finish(a,"large")
assert(fetches[b])
finish(b,"large")
finish("small","small")
local reader=stream.reader({query=function(sql,params)
    assert(sql=="SELECT data FROM images WHERE key = ?" and #params==1)
    return {after=function(_,ok,fail)
        if params[1]=="old" then fail() else ok({{data=params[1]}}) end
    end}
end},function(k,cb) cb("fallback:"..k) end)
local got={}
for _,key in {"Zg","Zm8","Zm9v","old"} do reader(key,function(s) table.insert(got,s) end) end
assert(table.concat(got,",")=="Zg==,Zm8=,Zm9v,fallback:old")
print("streaming: local reads, padding, compatibility and large job pressure passed")

-- Frame pacing: decodes that land together are shown a frame at a time within
-- a pixel budget that halves on a missed frame and grows back on clean ones.
do
    local px=function(key) return {x=0,y=0,w=1024,h=1024,key=key} end
    local nodes={}
    for i=1,8 do
        table.insert(nodes,{box={x=(i-1)*60,y=0,w=50,h=50},fill={{src="img:v"..i}}})
    end
    local proots=state({{id="P",nodes=nodes}})
    local pdetach=stream.watch(proots,state({x=0,y=0,zoom=1}),state({w=500,h=300}))
    local timers,frames,decodes,shown={},{},{},{}
    local index=0
    local pui={
        after=function(_,f) table.insert(timers,f) end,
        next_frame=function(f)
            table.insert(frames,f)
            return true
        end,
        decode_image=function(s)
            return {after=function(_,ok) table.insert(decodes,function() ok(px(s)) end) end}
        end,
    }
    local pdraw={images={},fetch=function(k,cb)
        cb(k)
    end}
    local pwant=stream.queue(pui,pdraw,function(k) table.insert(shown,k) end)
    local function settle()
        local n=0
        while #timers>0 do
            n+=1
            assert(n<200,"timers failed to settle")
            table.remove(timers,1)()
        end
    end
    local function land()
        -- Every decode in flight finishes in the same instant.
        while #decodes>0 do
            local list=decodes
            decodes={}
            for _,f in list do f() end
            settle()
        end
    end
    local function frame(skip)
        index+=1+(skip or 0)
        local list=frames
        frames={}
        local before=#shown
        for _,f in list do f(index,1000/120) end
        settle()
        return #shown-before
    end
    stream.moved(true)
    settle()
    land()
    -- The first picture of a burst is shown at once, the rest wait for frames.
    assert(#shown==1,"first: "..#shown)
    pwant("thumb")
    settle()
    land()
    assert(#shown==1 and #frames==1,"a burst was shown in one go")
    -- Budget 2 Mpx: two 1 Mpx pictures per frame, never the ask ahead of
    -- anything visible.
    assert(frame()==2)
    assert(frame(2)==1,"a missed frame did not halve the budget")
    assert(frame(5)==1,"the floor must still show one picture a frame")
    local thumb_at=nil
    local guard=0
    while #frames>0 do
        guard+=1
        assert(guard<40)
        frame()
    end
    for i,k in shown do if k=="thumb" then thumb_at=i end end
    assert(#shown==9 and thumb_at==9,"order: "..table.concat(shown,","))
    for i=1,8 do assert(type(pdraw.images["v"..i])=="table") end
    -- Clean full frames grow the budget back.
    local more={}
    for i=1,12 do table.insert(more,"g"..i) end
    for _,k in more do pwant(k) end
    settle()
    land()
    local per={}
    while #frames>0 do table.insert(per,frame()) end
    assert(per[#per-1]==2 or per[#per]==2,"budget never grew back: "..table.concat(per,","))
    pdetach()
    -- A host that declines a frame (unmounted, virtual) falls back to timers.
    local odraw={images={},fetch=function(k,cb)
        cb(k)
    end}
    local oshown,otimers={},{}
    local oui={
        after=function(_,f) table.insert(otimers,f) end,
        next_frame=function() return false end,
        decode_image=function(s) return {after=function(_,ok) ok(px(s)) end} end,
    }
    local owant=stream.queue(oui,odraw,function(k) table.insert(oshown,k) end)
    for i=1,6 do owant("o"..i) end
    local n=0
    while #otimers>0 do
        n+=1
        assert(n<200)
        table.remove(otimers,1)()
    end
    assert(#oshown==6,"timer fallback lost pictures: "..#oshown)
end
print("streaming: frame pacing, adaptive budget, ask order and timer fallback passed")
