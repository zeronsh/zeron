-- luau design-lab/tests/feedback_test.luau -a "$(cat design-lab/overlay/tab/board.luau)"
local Feedback = require("../feedback")
local function state(_,value)
    local function read() return value end
    return {get=read,peek=read,set=function(_,v) value=v end}
end
local sid = "chat"
local sent, inserts, notices, linked = {}, {}, {}, {}
local create, last, finish
local host = {
    id=function() return "msg-"..#sent end,
    current=function() return sid end,
    notice=function(msg) table.insert(notices,msg) end,
    create=function(req)
        assert(req.project == "project")
        return {after=function(_,cb) create=cb end}
    end,
    send=function(req)
        table.insert(sent,req)
        return {after=function(_,cb) finish=cb end}
    end,
    link=function(id) table.insert(linked,id) end,
}
Feedback.bind(function() return {project="project"}, {model="local"} end)
local ui = {
    state=state,now=function() return 100 end,
    invoke=function(id,t)
        if id == "zeron.compose.insert" then table.insert(inserts,t)
        elseif t.kind=="design-feedback" then
            t.plugin="design-lab"
            last=t
            Feedback.handle(t,host)
        end
    end,
}
local mod = assert(loadstring(...))
setfenv(mod,setmetatable({require=function(name)
    if name=="./pointer" then return {ui=ui} end
    if name=="../zeron" then return function() return {open=function() end,toast=host.notice} end end
    return {}
end},{__index=getfenv()}))
local board=mod()
local src={did="demo",name="Example",selection=state(nil,{"unrelated"})}
local function note(n)
    return {id="pin"..n,n=n,text="Adjust "..n,target='Button "Save"',node="cta",
        screen="Main",zone={x=1,y=2,w=3,h=4}}
end
board.saved(src,sid,note(1))
assert(#sent==0)
board.toggle(src.did,sid)
assert(board.auto(src.did,sid) and not board.auto(src.did,nil))
board.saved(src,sid,note(2))
assert(#sent==1 and sent[1].session==sid and #inserts==0)
for _,s in {'Button "Save"',"Pin #2","layer cta","w=3.0","did=demo","Adjust 2"} do
    assert(string.find(sent[1].text,s,1,true),s)
end
assert(not string.find(sent[1].text,"unrelated"))
Feedback.handle(last,host)
board.saved(src,sid,note(3))
assert(#sent==1)
finish()
assert(#sent==2)
board.saved(src,sid,note(4))
sid="another"
finish()
assert(#sent==2)
sid="chat"
board.toggle(src.did,sid)
board.saved(src,sid,note(5))
board.attach(src,sid,"also this")
assert(#sent==2 and #inserts==1 and inserts[1].session==sid)
for _,n in {1,5} do assert(string.find(inserts[1].text,"Pin #"..n,1,true)) end
assert(not string.find(inserts[1].text,"Pin #2",1,true))
board.toggle(src.did,nil)
board.saved(src,nil,note(6))
assert(create and #sent==2)
board.toggle(src.did,nil)
create("cancelled")
assert(#sent==2)
board.toggle(src.did,nil)
board.saved(src,nil,note(7))
board.saved(src,nil,note(8))
create("dedicated")
assert(#sent==3 and sent[3].session=="dedicated" and sent[3].fresh and sent[3].model=="local")
finish()
assert(#sent==4 and sent[4].session=="dedicated" and not sent[4].fresh)
finish()
assert(linked[1]=="dedicated")
print("Feedback routing passed")
