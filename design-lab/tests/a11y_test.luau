-- luau design-lab/tests/a11y_test.luau -a "$(cat design-lab/overlay/tab/a11y.luau)" "$(cat design-lab/overlay/tab/ext/p01_integration.luau)"
local a11y_src, ext_src = ...
local A = assert(loadstring(a11y_src))()

local function near(a, b) return math.abs(a - b) < 0.02 end

-- parsing
assert(select("#", A.parse("nope")) >= 1 and A.parse("nope") == nil)
assert(A.parse("#12") == nil and A.parse("#zzzzzz") == nil)
local r, g, b, a = A.parse("#fff")
assert(r == 1 and g == 1 and b == 1 and a == 1)
r, g, b, a = A.parse("#00000080")
assert(r == 0 and near(a, 0.5))

-- WCAG reference values
assert(near(A.ratio({0, 0, 0}, {1, 1, 1}), 21))
assert(near(A.ratio({1, 1, 1}, {1, 1, 1}), 1))
local gr, gg, gb = A.parse("#767676")
assert(near(A.ratio({gr, gg, gb}, {1, 1, 1}), 4.54))

local function solid(c, op) return {{k="solid", color=c, op=op}} end
local roots = {{nodes={
    {id="f", t="frame", fill=solid("#1e1e1e")},
    {id="t1", t="text", p="f", fill=solid("#ffffff"), text={s="Hello", size=14}},
    {id="t2", t="text", p="f", fill=solid("#333333"), text={s="Low", size=14}},
    {id="t3", t="text", p="f", fill=solid("#777777"), text={s="Big", size=32}},
    {id="g", t="frame", fill={{k="gradient", stops={{color="#000000"}}}}},
    {id="t4", t="text", p="g", fill=solid("#ffffff"), text={s="On gradient"}},
    {id="t5", t="text", fill=solid("#000000", 0.5), text={s="Half black on canvas", size=12}},
    {id="half", t="frame", fill=solid("#00000080")},
    {id="t6", t="text", p="half", fill=solid("#ffffff"), text={s="White over half black", size=14}},
    {id="t7", t="text", fill={{k="image", src="img:x"}}, text={s="Image text"}},
    {id="r", t="rect", fill=solid("#ff0000")},
}}}
local by = A.items(roots)
local c1 = A.check(by, "t1", "#ffffff")
assert(c1.aa and c1.aaa and c1.ratio > 16, "white on #1e1e1e")
local c2 = A.check(by, "t2", "#ffffff")
assert(not c2.aa and c2.ratio < 2)
local c3 = A.check(by, "t3", "#ffffff")
assert(c3.large and c3.ratio >= 3 and c3.aa, "large text uses 3:1, got " .. c3.ratio)
assert(not c3.aaa)
local c4 = A.check(by, "t4")
assert(c4.ratio == nil and string.find(c4.reason, "gradient"))
local c5 = A.check(by, "t5", "#ffffff")
assert(near(c5.ratio, 3.95) or (c5.ratio > 3.5 and c5.ratio < 4.5), "half black on white: " .. c5.ratio)
assert(not c5.aa)
local c6 = A.check(by, "t6", "#ffffff")
assert(c6.ratio > 3.5 and c6.ratio < 4.6, "white over 50% black on white canvas: " .. c6.ratio)
local c6d = A.check(by, "t6", "#000000")
assert(c6d.ratio > 18, "same on a black canvas: " .. c6d.ratio)
assert(A.check(by, "t7").reason == "Text uses a gradient or image paint")
assert(A.check(by, "r") == nil and A.check(by, "missing") == nil)
assert(A.large({size=19, weight=700}) and not A.large({size=19, weight="400"}) and A.large({size=24}))
assert(A.format(4.5) == "4.5 : 1", A.format(4.5))
assert(A.format(21) == "21 : 1", A.format(21))
assert(A.format(16.08) == "16.08 : 1")

local bad, checked = A.failing(roots, "#ffffff")
assert(checked == 5, "checked " .. checked)
assert(#bad == 3 and bad[1] == "t2" and bad[2] == "t5" and bad[3] == "t6", table.concat(bad, ","))

-- cycles in parents do not hang
local loop = A.items({{nodes={{id="a", t="frame", p="b"}, {id="b", t="frame", p="a"}, {id="x", t="text", p="a", fill=solid("#000"), text={s="x"}}}}})
assert(A.check(loop, "x", "#ffffff").ratio == 21)

-- the extension: inspector, palette and context menu
local selected = {}
local toasts = {}
local source = {
    roots = {peek=function() return roots end},
    selection = {set=function(_, ids) selected = ids end},
}
local ui = {row=function(p) p.kind="row" return p end, text=function(p) p.kind="text" return p end}
local Kit = {
    section=function(_L, title, _a, body) return {kind="section", title=title, body=body} end,
    text=function(_L, s) return {kind="text", s} end,
}
local ExtHub = {list=function() return {{id="01-integration"}, {id="05-selection"}} end, errors={}}
local mod = assert(loadstring(ext_src))
setfenv(mod, setmetatable({require=function(name)
    if name == "../pointer" then return {ui=ui} end
    if name == "../a11y" then return A end
    if name == "../parity_ext" then return ExtHub end
    if name == "../../zeron" then return function() return {service=function() return {call=function(_, method)
        assert(method == "parity_status")
        return {after=function(_, ok) ok({extensions={"01-integration"}, errors={}}) end}
    end} end} end end
    error("unexpected require " .. name)
end}, {__index=getfenv()}))
local ext = mod()
local ctx = {source=source, Kit=Kit, L={board="#ffffffff", accent_soft="#1", accent_fg="#2", danger="#3", pre="#4"},
    selection=function() return {} end,
    toast=function(t, body, tone) table.insert(toasts, {t, body, tone}) end}

local sec = ext.inspector(ctx, {"t2"})
assert(sec.title == "Contrast" and sec.body[1].id == "contrast-row")
assert(string.find(sec.body[1][1][1], " : 1", 1, true))
assert(sec.body[1][2][1][1] == "AA" and sec.body[1][2][1].color == "#3", "failing AA chip uses danger")
assert(ext.inspector(ctx, {"t1"}).body[1][3][1].color == "#2", "passing AAA chip uses accent")
assert(ext.inspector(ctx, {"t4"}).body[1][1] == "Background is an image, gradient or shader")
assert(ext.inspector(ctx, {"f"}) == nil and ext.inspector(ctx, {"t1", "t2"}) == nil)

local acts = {}
ext.actions(ctx, function(a) table.insert(acts, a) end)
assert(acts[1].label == "Check text contrast" and acts[1].section == "Review")
acts[1].run()
assert(#selected == 3 and toasts[#toasts][3] == "danger", "failing layers selected")
assert(string.find(toasts[#toasts][1], "3 of 5", 1, true))
acts[2].run()
assert(string.find(toasts[#toasts][2], "05-selection", 1, true))
assert(toasts[#toasts][1] == "2 editor extensions, service 1" and toasts[#toasts][3] == "info", toasts[#toasts][1])

local rows = {}
ext.context_menu(ctx, {"f"}, function(label, _k, fn) table.insert(rows, {label, fn}) end)
assert(rows[1][1] == "Check text contrast")
selected = {}
rows[1][2]()
assert(#selected == 1 and selected[1] == "t2", "only text inside the frame")
rows = {}
ext.context_menu(ctx, {}, function(label) table.insert(rows, label) end)
assert(#rows == 0)
print("a11y_test ok")
