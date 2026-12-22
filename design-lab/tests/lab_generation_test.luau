-- luau design-lab/tests/lab_generation_test.luau -a "$(cat design-lab/overlay/tab/lab.luau)"
local composed, toasts = {}, {}
local zeron = {
    compose=function(text) table.insert(composed, text) end,
    toast=function(msg) table.insert(toasts, msg) end,
    service=function() error("palette handoff must not call the service") end,
}
local mod = assert(loadstring(...))
setfenv(mod, setmetatable({require=function(name)
    if name == "./pointer" then return {ui={}} end
    if name == "../zeron" then return function() return zeron end end
    if name == "../catalog" then return {} end
    return {}
end}, {__index=getfenv()}))
local Lab = mod()

local function has(text, s) assert(string.find(text, s, 1, true), "missing: " .. s .. "\n" .. text) end
local function lacks(text, s) assert(not string.find(text, s, 1, true), "unexpected: " .. s .. "\n" .. text) end

local selected = {}
local src = {did="d1", name="Board"}
local acts = {}
Lab.actions(src, function() return selected end, function() error("no edits") end, acts)
local function run(label)
    for _,a in acts do if a.label == label then a.run() return end end
    error("no action " .. label)
end
for _,label in {"Open in second window", "Export design file copy…", "Export design project with assets…",
        "Merge review comments…", "Fill from local image…"} do
    local found = false
    for _,a in acts do found = found or a.label == label end
    assert(found, "lost action " .. label)
end

local function common(text)
    for _,s in {"did=d1", "Board", "design_state", "expectedVersion", "generation (worker, localImage, busy)",
            "latest returned version", "Brief: "} do has(text, s) end
    for _,s in {"design-image", "zeron plugin", "on-device model"} do lacks(text, s) end
end

-- SVG into the one selected frame
selected = {"frame-7"}
run("Draft SVG request for agent…")
local svg = composed[#composed]
common(svg)
for _,s in {"Selected layers: frame-7", 'design_svg {did="d1", target="frame-7", expectedVersion, svg}', "inside that frame"} do has(svg, s) end
lacks(svg, "Generate(")
lacks(svg, "GPT Image")
has(svg, "Use no external provider for SVG")

-- SVG with no selection makes a frame, still targeted
selected = {}
run("Draft SVG request for agent…")
local fresh = composed[#composed]
common(fresh)
has(fresh, "No layer selected.")
has(fresh, "target=<new frame id>")

-- SVG with two layers selected asks for one frame and drafts nothing
local before = #composed
selected = {"a", "b"}
run("Draft SVG request for agent…")
assert(#composed == before and toasts[#toasts]:find("Select one frame"), "multi-select SVG should be refused")

-- Image request uses Generate, design_generate ticket and needs_agent fallback
selected = {"hero", "logo"}
run("Draft image request for agent…")
local img = composed[#composed]
common(img)
for _,s in {'Generate("hero", brief, "image")\nGenerate("logo", brief, "image")', "design_execute on did=d1",
        "design_generate {ticket}", "applies itself unless the layer changed", 'status="needs_agent"',
        "enabled in this chat and I authorized it", 'design_media {did="d1", base64, target=<layer>, expectedVersion}',
        "ask me for a local image"} do has(img, s) end
lacks(img, "design_svg")
lacks(img, "Do not use the file format or any other provider")
has(img, "unless GPT Image is authorized")
local snippet = assert(img:match("(Generate%(.-%)\nGenerate%(.-%))\n"))
local targets = {}
local f = assert(loadstring(snippet))
setfenv(f, {brief="sample",Generate=function(id, prompt, kind)
    assert(prompt == "sample" and kind == "image")
    table.insert(targets, id)
end})
f()
assert(table.concat(targets, ",") == "hero,logo")

selected = {}
run("Draft image request for agent…")
has(composed[#composed], "a new frame sized for the image and Generate(<frame id>")

-- ids with quotes stay valid Luau in the snippet
local q = Lab.request({did="d2"}, {'we"ird'}, "image")
has(q, 'Generate("we\\"ird"')
has(q, "Design Lab · Design (did=d2)")

print("lab_generation_test ok")
