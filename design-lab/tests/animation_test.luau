-- Read/replace with a competing editor. Run from the checkout after assembly.
local codec = require("../overlay/tab/timeline")
local bind = require("../overlay/engine/animation")
local stored, racing, events = nil, false, {}
local function async(value) return {await=function() return value end} end
local db = {
    query=function(sql,args)
        assert(args[1]=="board")
        return async(if stored then {{data=stored}} else {})
    end,
    exec=function(sql,args)
        if string.find(sql,"INSERT",1,true) then
            stored = stored or args[2]
        elseif string.find(sql,"UPDATE",1,true) then
            if racing then stored = codec.encode(codec.blank()) end
            if args[4] == stored then stored = args[1] end
        end
        return async(true)
    end,
}
local tool=bind({db=db,json={decode=codec.decode}}, {exists=function(id) return id=="board" end},
    {key=function(data) return "rev-"..data end},codec,
    function(kind,e)
        assert(kind=="timeline" and e.did=="board" and e.data==stored)
        table.insert(events,e)
    end)
local start=tool({did="board"})
assert(start.revision=="new" and codec.decode(start.data).v==1)
local doc=codec.blank()
codec.set_key(doc,"cta","x",500,10)
local first=tool({did="board",expected=start.revision,data=codec.encode(doc)})
assert(first.data==stored and first.revision==tool({did="board"}).revision and #events==1)
assert(codec.pose(codec.decode(stored),"cta",500).x==10)
assert(not pcall(tool,{did="missing"}))
assert(not pcall(tool,{did="board",data=first.data,expected="new"}))
assert(not pcall(tool,{did="board",data='{"v":1,"tracks":{"cta":{"typo":[]}}}',expected=first.revision}))
assert(not pcall(tool,{did="board",data="{}",expected=first.revision}))
assert(not pcall(tool,{did="board",data=first.data}))
assert(#events==1)
codec.set_key(doc,"cta","x",600,30)
local second=tool({did="board",data=codec.encode(doc),expected=first.revision})
assert(#events==2 and first.revision~=second.revision)
racing=true
assert(not pcall(tool,{did="board",data=first.data,expected=second.revision}))
assert(stored==start.data and #events==2)
print("Animation tool passed")
