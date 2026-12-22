--!nonstrict
-- Edits made in Vu on a real library (shadcn) come back to Pen as exactly
-- those edits; everything else stays as it was. And one page of a paged
-- document can be imported alone.
local L = require("./lib")
local Pen, J, U = L.Pen, L.J, L.U
local fixtures = require((...) .. "/all")

local src = J.decode(fixtures.doc_pencil_shadcn)
local d = L.stored(Pen.fromPen(J.decode(fixtures.doc_pencil_shadcn)))

-- an Instance at the top of a screen, an override inside one, a token
local inst, over = nil, nil
L.walk(d.children, function(n, parent)
	if n.type == "instance" and inst == nil and parent ~= nil and n.pen == nil then
		inst = n
	end
	if n.type == "instance" and over == nil and type(n.descendants) == "table" and n.pen == nil then
		for k, v in n.descendants do
			if type(v) == "table" and type(v.content) == "string" and over == nil then
				over = { n = n, k = k }
			end
		end
	end
end)
L.check(inst ~= nil and over ~= nil, "found an Instance and a text override")
inst.x = (inst.x or 0) + 13
over.n.descendants[over.k].content = "Edited in Vu"
local tok = next(d.tokens)
local before_tok = J.encode(d.tokens[tok])
d.tokens[tok] = { type = d.tokens[tok].type, value = if d.tokens[tok].type == "color" then "#123456" else d.tokens[tok].value }

local problems = L.draw(d)
local back = L.stored(Pen.toPen(d))
local diff = L.diff(src, back, 50)
print("  " .. table.concat(diff, "\n  "))
local want = 0
for _, line in diff do
	if string.find(line, '%.x: ') or string.find(line, "Edited in Vu", 1, true) or string.find(line, ".variables." .. tok, 1, true) then
		want += 1
	end
end
L.check(#diff > 0 and want == #diff, `only the edits differ ({#diff} paths, {want} expected)`)
L.check(J.encode(d.tokens[tok]) ~= before_tok, "token edited")
local _ = problems

-- one page alone
local paged = {
	version = "2.26",
	children = {
		{ type = "page", id = "a", name = "A", children = { { type = "ref", id = "use", ref = "comp" } } },
		{ type = "page", id = "b", name = "B", children = { { type = "frame", id = "comp", reusable = true, width = 10, height = 10 } } },
	},
}
local only = Pen.fromPen(U.deep_copy(paged), { page = "A" })
L.check(#only.children == 1 and only.children[1].ref == "comp", "page A alone: its ref keeps the id")
local both = Pen.toPen(L.stored(Pen.fromPen(U.deep_copy(paged))))
L.check(#both.children == 2 and both.children[2].children[1].id == "comp" and both.children[1].children[1].id == "use", "pages come back with their nodes")

L.done("edits")
