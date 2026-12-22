--!nonstrict
-- Lab clips between windows, end to end, under a fake host (p08_fake.luau)
-- with lane 12 present: the real patched Canvas, lane 01's extension hub,
-- lane 12's window modules and its real service handlers (engine/ext/
-- p12_media.luau: p12_copy, p12_clip, p12_svg), applying every edit to a real
-- Design with the engine's ops. The window's plugin library has no JSON
-- decoder and the window no global zeron, as in Zeron.
--
--   luau tab/p08_clip_harness.luau -a <variant> <control|final>
--
-- Two windows A and B hold different Designs. A copies a card (a frame with
-- a text and a filled rectangle); B pastes it. Each paste must make exactly
-- one edit that adds exactly the copied layers (types, names, text, fills,
-- sizes, child places; fresh ids), whether by Ctrl+V on the Canvas, Ctrl+V
-- through the editor's keys, or the palette's Paste image or SVG. Also:
-- malformed clips paste nothing (and nothing else in their place), the
-- fallbacks (the window's own copy, no clipboard grant, no clip, the
-- interactions clipboard) and two windows sharing one VM and engine.
--
-- `decode` checks need lane 12 to read another window's clip. `control`: a
-- lane 12 build known to lack that (it decodes with zeron.json in the
-- window) must fail them, and only them, with its known message: the suite
-- sees the bug. `final`: every check must pass.

local VARIANT, MODE = ...
VARIANT = VARIANT or "combo"
MODE = MODE or "final"

local Fake = require("../p08_fake")
local Pan = Fake.Pan
local state = Pan.state
do
	local base = Pan.ui.use_state
	Pan.ui.use_state = function(v)
		local s = base(v)
		function s:set_key(path, x)
			local top = table.clone(self.v or {})
			local at = top
			for k = 1, #path - 1 do
				local nxt = table.clone(at[path[k]] or {})
				at[path[k]] = nxt
				at = nxt
			end
			at[path[#path]] = x
			self.v = top
		end
		return s
	end
end

local Edit = require("../engine/edit")
local Ops = require("../engine/ops")
local Text = require("../engine/text")
local U = require("../engine/util")
Text.use(function(s, o)
	return #s * o.size * 0.5, o.size * 1.25
end)

local Media = require("./media_clipboard")
local IaClip = require("./ia_clip")
local Ext = require("./parity_ext")
local CanvasP08 = require("./canvas_p08")
local Canvas = require("./canvas")
local Service = require("../engine/ext/p12_media")

-- Results ----------------------------------------------------------------------------------
local results = {} -- { group, what, ok, got }
local function check(group: string, what: string, ok: any, got: any?)
	table.insert(results, { group = group, what = what, ok = ok and true or false, got = got })
end

-- Windows ----------------------------------------------------------------------------------
local windows = {}
local by_did = {}

local function roots_of(d: any): { any }
	local out = {}
	for _, r in Edit.draft(d):laid_out(nil) do
		local nodes = {}
		local function walk(n, parent)
			local b = n.__box or { x = 0, y = 0, w = 0, h = 0 }
			table.insert(nodes, { id = n.id, t = n.type, p = parent, box = { x = b.x, y = b.y, w = b.w, h = b.h } })
			for _, c in n.children or {} do
				walk(c, n.id)
			end
		end
		walk(r, nil)
		table.insert(out, { id = r.id, v = 1, nodes = nodes })
	end
	return out
end

local function window(did: string, children: { any }): any
	local w: any = { did = did, edits = {}, toasts = {} }
	w.design = { did = did, doc = { children = children } }
	local selected = state({})
	local roots = state(roots_of(w.design))
	roots.rev = 1
	local live = {}
	function roots:set_live(ri, l)
		live[ri] = l or nil
	end
	function roots:live_at(ri)
		return live[ri] ~= nil
	end
	local function refresh()
		roots:set(roots_of(w.design))
		roots.rev += 1
	end
	local source: any = { did = did, roots = roots, selection = selected, dark = state(false), flashes = state({}) }
	-- The service's `edit`: the engine's ops on this window's Design.
	function source.edit(ops, label, eo)
		local rec = { ops = ops, label = label }
		table.insert(w.edits, rec)
		local dr = Edit.draft(w.design)
		local before = U.deep_copy(w.design.doc)
		local ok, made = pcall(Ops.run, dr, ops)
		if not ok then
			w.design.doc = before
			rec.err = if type(made) == "table" and made.draft_error then made.draft_error else tostring(made)
		else
			rec.made = made
			refresh()
		end
		if eo and eo.done then
			eo.done(ok, if ok then { ids = made, version = #w.edits } else rec.err)
		end
	end
	function source.select(ids)
		selected:set(ids)
	end
	-- As lane 12 patches the editor's source.copy: the system clipboard
	-- first, then the service's copy (its clipboard holds the same layers).
	function source.copy(ids, _cut, done)
		pcall(Media.on_copy, { source = source }, ids)
		local ok, clip = pcall(Ops.clip, Edit.draft(w.design), ids)
		if ok then
			Ops.clipboard = clip
			IaClip.layers_copied()
		end
		if done then
			done(ok)
		end
	end
	source.undo = function() end
	source.redo = function() end
	w.source = source
	w.selected = selected
	Canvas({ source = source, id = did, tool = state("move"), expose = function(a)
		w.api = a
	end })
	for _, p in Pan.overlays do
		if p.id == "design-canvas-" .. did then
			w.board = p
		end
	end
	assert(w.board and w.api, "canvas not built for " .. did)
	w.api.view:set({ x = 0, y = 0, zoom = 1 })
	w.ctx = {
		source = source,
		edit = source.edit,
		L = {},
		selection = function()
			return selected:peek() or {}
		end,
		api = function()
			return w.api
		end,
		toast = function(t, b, tone)
			table.insert(w.toasts, { title = t, body = b, tone = tone })
		end,
	}
	CanvasP08.set_ext_ctx(source, w.ctx)
	windows[did] = w
	by_did[did] = w
	return w
end

-- Lane 12's service, as the engine installs a service extension.
Service.install({
	zeron = { json = { encode = Fake.json_encode, decode = Fake.json_decode } },
	serve = function(name: string, fn: any)
		Fake.handlers[name] = fn
	end,
	held = function(did: string): any
		local w = by_did[did]
		if not w then
			error("not_found: no Design " .. tostring(did), 0)
		end
		return w.design
	end,
})

local function card(prefix: string): { any }
	return {
		{ id = prefix .. "card", type = "frame", name = "Card", x = 40, y = 30, width = 200, height = 120, fill = "#FFFFFF", children = {
			{ id = prefix .. "title", type = "text", name = "Title", x = 16, y = 12, content = "Hello", fontSize = 16, fill = "#111111" },
			{ id = prefix .. "swatch", type = "rectangle", name = "Swatch", x = 16, y = 50, width = 60, height = 40, fill = "#FF0000", cornerRadius = 4 },
		} },
	}
end
local A = window("dA", card("a-"))
local B = window("dB", { { id = "b-other", type = "rectangle", name = "Other", x = 400, y = 400, width = 10, height = 10, fill = "#00FF00" } })

-- What a pasted layer must be (ids and the top layer's place aside).
local function sig(n: any, top: boolean?): string
	local parts = { tostring(n.type), tostring(n.name), tostring(n.content), tostring(n.fill), tostring(n.width), tostring(n.height), tostring(n.cornerRadius) }
	if not top then
		table.insert(parts, tostring(n.x))
		table.insert(parts, tostring(n.y))
	end
	local kids = {}
	for _, c in n.children or {} do
		table.insert(kids, sig(c))
	end
	return table.concat(parts, ",") .. "[" .. table.concat(kids, ";") .. "]"
end
local function all_ids(list: any, out: { [string]: number })
	for _, n in list or {} do
		out[n.id] = (out[n.id] or 0) + 1
		all_ids(n.children, out)
	end
end
local WANT = sig(A.design.doc.children[1], true)

local function snapshot(w: any): any
	return { edits = #w.edits, toasts = #w.toasts, tops = #w.design.doc.children, doc = U.deep_copy(w.design.doc) }
end

local function ctrl_v(): any
	return { key = "v", shift = false, ctrl = true, alt = false, meta = false, cmd = true, repeat_ = false, editing = false }
end

local function paste(w: any, how: string)
	if how == "canvas" then
		w.board.on_key(ctrl_v())
	elseif how == "editor" then
		local k = ctrl_v()
		k.p08_ext = true
		if not Ext.key(w.ctx, k) then
			w.api.key(k)
		end
	elseif how == "palette" then
		local acts = {}
		Ext.actions(w.ctx, acts)
		local row = nil
		for _, a in acts do
			if a.label == "Paste image or SVG" then
				row = a
			end
		end
		assert(row, "no Paste image or SVG row in the palette")
		row.run()
	end
	Fake.tick()
end

-- The edits since `snap`, and whether exactly one added exactly the card.
local function one_card(group: string, name: string, w: any, snap: any)
	local new = {}
	for i = snap.edits + 1, #w.edits do
		table.insert(new, w.edits[i])
	end
	local labels = {}
	for _, e in new do
		table.insert(labels, (e.label or "?") .. (if e.err then " (failed: " .. e.err .. ")" else ""))
	end
	local toasts = {}
	for i = snap.toasts + 1, #w.toasts do
		local t = w.toasts[i]
		table.insert(toasts, `{t.title}: {t.body}`)
	end
	local got = `edits [{table.concat(labels, ", ")}] toasts [{table.concat(toasts, ", ")}]`
	check(group, name .. ": exactly one edit", #new == 1 and new[1].err == nil, got)
	local tops = w.design.doc.children
	check(group, name .. ": exactly one layer added on top", #tops == snap.tops + 1, `{#tops - snap.tops} added; ` .. got)
	local added = tops[#tops]
	check(group, name .. ": the copied card, content and all", added ~= nil and #tops == snap.tops + 1 and sig(added, true) == WANT,
		if added then sig(added, true) else "nothing")
	local ids = {}
	all_ids(tops, ids)
	local dup = nil
	for id, n in ids do
		if n > 1 then
			dup = id
		end
	end
	check(group, name .. ": ids unique in the Design", dup == nil, dup)
	local fresh = added and not string.find(tostring(added.id), "^a%-")
	if w ~= A then
		check(group, name .. ": fresh ids in another Design", fresh, added and added.id)
	end
	check(group, name .. ": no error toast", #toasts == 0 or not string.find(table.concat(toasts, " "), "failed", 1, true), table.concat(toasts, ", "))
end

local function nothing_added(group: string, name: string, w: any, snap: any, want_toast: boolean?)
	local added = #w.design.doc.children - snap.tops
	local inserts = 0
	for i = snap.edits + 1, #w.edits do
		local e = w.edits[i]
		if not e.err then
			for _, op in e.ops or {} do
				if op.op == "paste" or op.op == "insert" then
					inserts += 1
				end
			end
		end
	end
	check(group, name .. ": nothing pasted", added == 0 and inserts <= 1, `{added} layers, {inserts} paste edits`)
	check(group, name .. ": the Design unchanged", Fake.json_encode(w.design.doc) == Fake.json_encode(snap.doc))
	if want_toast then
		local t = w.toasts[#w.toasts]
		check(group, name .. ": says so", #w.toasts > snap.toasts and t and t.tone == "danger", t and `{t.title}: {t.body}`)
	end
end

-- Another process (another device's Zeron, or a window that never copied):
-- its service clipboard and lane 12's own-copy memory are empty.
local function another_process()
	Media.last_mark = nil
	Ops.clipboard = nil
	IaClip.reset()
end

local function copy_card()
	A.selected:set({ "a-card" })
	A.source.copy({ "a-card" }, false)
	Fake.tick()
end

-- 1. Another process, each way to paste ------------------------------------------------------
copy_card()
check("core", "copy put a Lab clip on the system clipboard", type((Fake.clip.types or {})[Media.MARK]) == "string",
	Fake.clip.types and "types" or "no types")
for _, how in { "canvas", "editor", "palette" } do
	another_process()
	B.selected:set({})
	local snap = snapshot(B)
	paste(B, how)
	one_card("decode", `another window, {how}`, B, snap)
	-- (A untouched)
	check("core", `another window, {how}: the copying window unchanged`, #A.design.doc.children == 1)
end

-- 2. Into a selected frame of B ----------------------------------------------------------------
do
	another_process()
	local snap = snapshot(B)
	B.selected:set({})
	-- (a frame in B to paste into)
	B.source.edit({ { op = "insert", node = { type = "frame", name = "Box", width = 300, height = 200 }, at = { x = 600, y = 0 } } }, "Draw frame")
	local box = B.design.doc.children[#B.design.doc.children]
	B.selected:set({ box.id })
	local snap2 = snapshot(B)
	paste(B, "canvas")
	local kids = box and (function()
		for _, n in B.design.doc.children do
			if n.id == box.id then
				return n.children or {}
			end
		end
		return {}
	end)() or {}
	check("decode", "into the selected frame: one edit", #B.edits == snap2.edits + 1)
	check("decode", "into the selected frame: the card inside it", #kids == 1 and sig(kids[1], true) == WANT, #kids)
	local _ = snap
end

-- 3. Malformed clips: nothing pasted, nothing else in their place ------------------------------
local SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#f00"/></svg>'
local bad = {
	{ "not JSON", "{nope" },
	{ "no clip marker", '{"nodes":[]}' },
	{ "a newer clip format", '{"zeronDesignClip":2,"nodes":[{"type":"rectangle"}],"boxes":[[0,0,1,1]]}' },
	{ "no layers", '{"zeronDesignClip":1,"nodes":[],"detached":[],"boxes":[]}' },
	{ "a layer without a type", '{"zeronDesignClip":1,"nodes":[{"name":"x"}],"boxes":[[0,0,1,1]]}' },
	{ "a bad box", '{"zeronDesignClip":1,"nodes":[{"type":"rectangle","width":1,"height":1}],"boxes":[["a",0,1,1]]}' },
	{ "text after the clip", '{"zeronDesignClip":1,"nodes":[{"type":"rectangle"}],"boxes":[[0,0,1,1]]} trailing' },
}
for _, b in bad do
	for _, how in { "canvas", "palette" } do
		another_process()
		B.selected:set({})
		Fake.clip = { text = SVG, types = { [Media.MARK] = b[2] } }
		local snap = snapshot(B)
		paste(B, how)
		nothing_added("core", `malformed ({b[1]}), {how}`, B, snap, true)
	end
end

-- 4. Fallbacks ---------------------------------------------------------------------------------
-- The window's own copy pasted back: the board's paste from the service clipboard.
do
	copy_card()
	local snap = snapshot(A)
	A.selected:set({})
	paste(A, "canvas")
	one_card("core", "the same window (the board's paste)", A, snap)
	local e = A.edits[#A.edits]
	check("core", "the same window: no clip in the edit (the service's clipboard)", e and e.ops[1] and e.ops[1].op == "paste" and e.ops[1].clip == nil)
end
-- Two windows of one VM and one engine: B's paste is the board's paste too.
do
	copy_card()
	local snap = snapshot(B)
	B.selected:set({})
	paste(B, "canvas")
	one_card("core", "two windows sharing one engine", B, snap)
end
-- No clipboard grant (reading types fails): the board's paste.
do
	copy_card()
	local read_type = Pan.ui.clipboard.read_type
	Pan.ui.clipboard.read_type = function()
		error("clipboard permission needed")
	end
	local snap = snapshot(B)
	B.selected:set({})
	paste(B, "canvas")
	Pan.ui.clipboard.read_type = read_type
	one_card("core", "no clipboard grant (the board's paste)", B, snap)
end
-- No clip on the clipboard, SVG text: one SVG paste, its layer.
do
	another_process()
	Fake.clip = { text = SVG }
	local snap = snapshot(B)
	B.selected:set({})
	paste(B, "canvas")
	local tops = B.design.doc.children
	local added = tops[#tops]
	check("core", "SVG text: exactly one edit", #B.edits == snap.edits + 1 and B.edits[#B.edits].err == nil)
	check("core", "SVG text: one layer, its rectangle", #tops == snap.tops + 1 and added and added.children and added.children[1]
		and added.children[1].type == "rectangle", added and added.type)
end
-- Interactions copied last: no layers pasted by any lane.
do
	copy_card()
	IaClip.put({ { trigger = "click", action = { type = "back" } } })
	local snap = snapshot(B)
	B.selected:set({ "b-other" })
	paste(B, "canvas")
	local added = #B.design.doc.children - snap.tops
	check("core", "interactions copied last: no layers pasted", added == 0, added)
	IaClip.reset()
end

-- Report ---------------------------------------------------------------------------------------
local failed = { core = {}, decode = {} }
local passed = 0
for _, r in results do
	if r.ok then
		passed += 1
	else
		table.insert(failed[r.group], r)
	end
end
for _, g in { "core", "decode" } do
	for _, r in failed[g] do
		print(`{if g == "decode" and MODE == "control" then "RED" else "FAIL"} [{g}] {r.what}` .. (if r.got ~= nil then ": " .. tostring(r.got) else ""))
	end
end
local decode_total = 0
for _, r in results do
	if r.group == "decode" then
		decode_total += 1
	end
end
print(`p08 clip {VARIANT} {MODE}: {passed} passed, {#failed.core} core failed, {#failed.decode} of {decode_total} decode failed`)
if MODE == "control" then
	-- The bug must show, every decode paste, with lane 12's known message.
	local symptom = #failed.decode > 0
	for _, r in failed.decode do
		if string.find(r.what, "exactly one edit", 1, true) and not string.find(tostring(r.got), "couldn't be read", 1, true) then
			symptom = false
		end
	end
	if #failed.core > 0 or not symptom then
		error(if #failed.core > 0 then "core failures" else "red control: the decode bug didn't show as expected")
	end
	print("RED CONTROL: lane 12's window-side decode fails as known; core paths hold")
else
	if #failed.core + #failed.decode > 0 then
		error("failures")
	end
	print("FINAL RETEST: every paste made exactly one edit with the copied layers")
end
