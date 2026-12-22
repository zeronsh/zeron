-- Run from design-lab with luau tests/pages_test.luau.
local pages = require("../overlay/engine/pages")
local children, ids = {}, {}
for i = 1, 103 do
    children[i] = {id=tostring(i)}
    table.insert(ids, 1, tostring(i))
end
local total = 0
local function prepare(chunk)
    total += #chunk
    local roots = {}
    for _, id in chunk do
        if id ~= "6" then table.insert(roots, {id=id}) end
    end
    return roots
end
local pending = ids
local all = {}
while #pending > 0 do
    local more = {}
    local nextRoot = pages(children, pending, 300000, more, prepare, true)
    local bytes = 0
    while true do
        local r, last = nextRoot(bytes)
        if not r then break end
        if bytes >= 300000 then
            table.insert(more,r.id)
        else
            table.insert(all, r.id)
            bytes += 100000
        end
        if last then assert(nextRoot(bytes) == nil) end
    end
    assert(#pending > #more)
    pending = more
end
assert(#all == 102)
for i, id in all do assert(tonumber(id) == (if i < 6 then i else i+1)) end
assert(total < #ids*2, "repeated layout of queued pages")
local large = pages(children, ids, 50000000, {}, prepare, false)
local before = total
assert(large(0) and total == before+#ids)
local one = pages(children, {"7"}, 300000, {}, prepare, true)
local r, last = one(0)
assert(last and r.id == "7")
assert(pages(children, {}, 300000, {}, prepare, true)(0)==nil)
print("Paging passed. Layout visits for 103 inputs:", before)
-- The overview comes with two bodies. The next page can request distant
-- screens first, even when document order puts them at the very end.
local tail = {}
local first = pages(children,ids,300000,tail,prepare,true,false,true)
assert(first(0).id=="1" and first(1).id=="2" and first(2)==nil)
assert(#tail==101 and tail[1]=="3")
local focus = pages(children,ids,300000,{},prepare,true,true,false)
assert(focus(0).id=="103" and focus(1).id=="102")
