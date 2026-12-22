local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
local adapt = require("../build/design-lab/engine/paint_runtime")
local function image(opts)
    opts.k,opts.src = "image","img:mock"
    return opts
end
local chrome, frost, gif, normal = image({}),image({live="shader/frost"}),image({gif=true}),image({})
local parent={id="p",clip=true,name="Example",box={x=10,y=20,w=150,h=40}}
local layers={parent,
    {id="s",p="p",name="Chrome Pro • silver",box={w=192,h=120},fill={chrome}},
    {id="f",p="p",box=parent.box,fill={frost}},
    {id="g",p="p",box=parent.box,fill={gif,normal}}}
adapt(layers)
assert(chrome.live:find("shader/chrome-pro\nExample\n",1,true)==1)
assert(frost.inputId and frost.live=="filter/"..frost.inputId.."/shader/frost")
assert(gif.live=="gif/mock")
assert(not normal.live)
assert(frost.src=="img:mock")
print("Display-only legacy crop, GIF, background and regular image checks passed")

local E = "../build/design-lab/engine/"
local S = require("./review_support")
local z = S.zeron
local tools = {}
z.tool = function(t) tools[t.name]=t.run end
require(E.."designs").init(z)
require(E.."images").init(z)
require(E.."comments").init(z)
require(E.."library").install(z,function() end,function() end,function(did)
    return {did=did,name="Test"}
end)
local job = tools.design_render({id="shader/chrome-pro",did="shared",text="Sample",uniforms='{"u_speed":0.6}'})
assert(job.live and job.fill[SavedNames.KEY].liveText=="Sample" and job.fill[SavedNames.KEY].shader.uniforms.u_speed==0.6)
local filter = tools.design_render({id="shader/frost",did="shared"})
assert(filter.backdrop and filter.placement:find("single overlay",1,true))
assert(tools.design_render({id="shader/frost",did="shared",still=true}).error)
print("Live agent defaults and image export guard passed")
