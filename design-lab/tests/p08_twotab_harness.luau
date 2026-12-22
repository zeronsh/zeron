--!nonstrict
-- One Design open in two tabs: Ctrl+V on a focused Canvas must reach its own
-- tab's editor. Two tabs on one Design share one source (init.luau keeps one
-- per Design); each Shell mount has its own extension ctx. Under a fake host
-- (p08_fake.luau): the real patched Canvas, lane 01's extension hub with
-- every applied lane's keys, lane 14's real Dialogs layer and library_nav
-- when lane 14 is in, edits applied to a real Design with the engine's ops.
--
--   luau tab/p08_twotab_harness.luau [no14]
--
-- A mount does what the patched Shell does for its editor: registers its
-- ctx with canvas_p08 (keeping the release it returns, if any), mounts
-- lane 14's Dialogs with `editor = ctx`, and mounts the Canvas with
-- `editor = ctx`. A close runs the Shell's cleanups. Checks are grouped:
-- "p08" (Ctrl+V routing, SVG paste and import) and "p14" (lane 14's
-- library paste dialog from the Canvas, which needs lane 14's delta).

local Fake = require("../p08_fake")
local Pan = Fake.Pan
local state = Pan.state

local Edit = require("../engine/edit")
local Ops = require("../engine/ops")
local Text = require("../engine/text")
local U = require("../engine/util")
Text.use(function(s, o)
	return #s * o.size * 0.5, o.size * 1.25
end)

local Ext = require("./parity_ext")
local IaClip = require("./ia_clip")
local CanvasP08 = require("./canvas_p08")
local Canvas = require("./canvas")
local okl, Libraries = pcall(require, "./libraries")
local okn, LNav = pcall(require, "./library_nav")
-- ("no14": lane 14's files are in the copy but its module wasn't applied)
local has14 = okl and okn and type(Libraries) == "table" and type(Libraries.Dialogs) == "function" and (...) ~= "no14"

local results = {}
local function check(group: string, what: string, ok: any, got: any?)
	table.insert(results, { group = group, what = what, ok = ok and true or false, got = got })
end

-- Which editor ctx the extension hub saw, per Ctrl+V.
local hub_ctxs = {}
do
	local key = Ext.key
	Ext.key = function(ctx, k)
		if type(k) == "table" and (k.key == "v" or k.key == "V") and k.cmd then
			table.insert(hub_ctxs, ctx)
		end
		return key(ctx, k)
	end
end

-- Designs and their shared sources ------------------------------------------------------------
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

local plan_reply: any = { same = true }
local function design(did: string): any
	local s: any = { did = did, edits = {} }
	s.design = { did = did, doc = { children = {
		{ id = did .. "-f", type = "frame", name = "Frame", x = 0, y = 0, width = 300, height = 200, children = {} },
		{ id = did .. "-r", type = "rectangle", name = "Rect", x = 400, y = 0, width = 40, height = 40, fill = "#FF0000" },
	} } }
	local roots = state(roots_of(s.design))
	roots.rev = 1
	local live = {}
	function roots:set_live(ri, l)
		live[ri] = l or nil
	end
	function roots:live_at(ri)
		return live[ri] ~= nil
	end
	local source: any = { did = did, roots = roots, selection = state({}), dark = state(false), flashes = state({}), page = state(nil) }
	function source.edit(ops, label, eo)
		local rec = { ops = ops, label = label }
		table.insert(s.edits, rec)
		local dr = Edit.draft(s.design)
		local before = U.deep_copy(s.design.doc)
		local ok, made = pcall(Ops.run, dr, ops)
		if not ok then
			s.design.doc = before
			rec.err = if type(made) == "table" and made.draft_error then made.draft_error else tostring(made)
		else
			rec.made = made
			roots:set(roots_of(s.design))
			roots.rev += 1
		end
		if eo and eo.done then
			eo.done(ok, if ok then { ids = made } else rec.err)
		end
	end
	function source.select(ids)
		source.selection:set(ids)
	end
	function source.copy(ids, _cut, done)
		local ok, clip = pcall(Ops.clip, Edit.draft(s.design), ids)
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
	-- (lane 14's library calls: the paste plan, as the test sets it)
	function source.lib_call(name, _args, ok, _fail)
		if name == "paste_plan" and ok then
			ok(plan_reply)
		end
	end
	s.source = source
	return s
end

-- Editors: what the patched Shell does per mount --------------------------------------------
local n_editors = 0
local function mount(d: any, view: any): any
	n_editors += 1
	local e: any = { name = "e" .. n_editors, d = d, toasts = {}, cleanups = {} }
	local source = d.source
	e.ctx = {
		source = source,
		edit = source.edit,
		L = {},
		tool = state("move"),
		selection = function()
			return source.selection:peek() or {}
		end,
		api = function()
			return e.api
		end,
		toast = function(t, b, tone)
			table.insert(e.toasts, { title = t, body = b, tone = tone })
		end,
	}
	e.release = CanvasP08.set_ext_ctx(source, e.ctx)
	if has14 then
		local base = Pan.ui.on_cleanup
		rawset(Pan.ui, "on_cleanup", function(f)
			table.insert(e.cleanups, f)
		end)
		Libraries.Dialogs({ L = {}, source = source, editor = e.ctx })
		rawset(Pan.ui, "on_cleanup", base)
		e.key = LNav.key(e.ctx)
	end
	Canvas({ source = source, id = e.name, editor = e.ctx, tool = state("move"), expose = function(a)
		e.api = a
	end })
	for _, p in Pan.overlays do
		if p.id == "design-canvas-" .. e.name then
			e.board = p
		end
	end
	assert(e.board and e.api, "canvas not built for " .. e.name)
	e.api.view:set(view)
	return e
end

local function close(e: any)
	e.closed = true
	for _, f in e.cleanups do
		pcall(f)
	end
	if type(e.release) == "function" then
		e.release()
	end
end

local function ctrl_v(): any
	return { key = "v", shift = false, ctrl = true, alt = false, meta = false, cmd = true, repeat_ = false, editing = false }
end

-- A Ctrl+V on `e`'s focused Canvas: the hub ctxs it reached, the edits made.
local function paste_on(e: any): (any, { any })
	local d = e.d
	local h0, e0 = #hub_ctxs, #d.edits
	e.board.on_key(ctrl_v())
	Fake.tick()
	local ctxs, edits = {}, {}
	for i = h0 + 1, #hub_ctxs do
		table.insert(ctxs, hub_ctxs[i])
	end
	for i = e0 + 1, #d.edits do
		table.insert(edits, d.edits[i])
	end
	return ctxs, edits
end

local function names(ctxs: { any }, eds: { any }): string
	local out = {}
	for _, c in ctxs do
		local who = "?"
		for _, e in eds do
			if e.ctx == c then
				who = e.name .. (if e.closed then "(closed)" else "")
			end
		end
		table.insert(out, who)
	end
	return "[" .. table.concat(out, ",") .. "]"
end

local function labels(edits: { any }): string
	local out = {}
	for _, x in edits do
		table.insert(out, tostring(x.label) .. (if x.err then "(failed)" else ""))
	end
	return "[" .. table.concat(out, ",") .. "]"
end

-- A Ctrl+V on `e` must reach only `e`'s editor, with one board paste.
local function routes(group: string, name: string, e: any, all: { any })
	local ctxs, edits = paste_on(e)
	check(group, name .. ": the hub saw this tab's editor, once", #ctxs == 1 and ctxs[1] == e.ctx, names(ctxs, all))
	check(group, name .. ": exactly one edit, a paste", #edits == 1 and edits[1].label == "Paste" and not edits[1].err, labels(edits))
end

local SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#f00"/></svg>'
local function plain_clipboard()
	Fake.clip = { text = "hello" }
end

-- 1. shared source, both close orders ----------------------------------------------------
local S = design("dS")
S.source.copy({ "dS-r" })
plain_clipboard()
do
	local A = mount(S, { x = 0, y = 0, zoom = 1 })
	local B = mount(S, { x = -600, y = -400, zoom = 1 })
	local all = { A, B }
	routes("p08", "shared, A then B mounted: Ctrl+V on A", A, all)
	routes("p08", "shared: Ctrl+V on B", B, all)
	S.source.selection:set({ "dS-f" })
	local _, edits = paste_on(A)
	local op = edits[1] and edits[1].ops and edits[1].ops[1]
	check("p08", "shared: a paste on A goes into the selected frame", op and op.into == "dS-f", op and tostring(op.into))
	S.source.selection:set({})
	close(B)
	routes("p08", "shared, B closed: Ctrl+V on A", A, all)
	close(A)
end
do
	local A = mount(S, { x = 0, y = 0, zoom = 1 })
	local B = mount(S, { x = -600, y = -400, zoom = 1 })
	local all = { A, B }
	close(A)
	routes("p08", "shared, A closed first: Ctrl+V on B", B, all)
	local C = mount(S, { x = 0, y = 0, zoom = 1 })
	table.insert(all, C)
	routes("p08", "shared, a third tab opened after: Ctrl+V on B", B, all)
	routes("p08", "shared, a third tab: Ctrl+V on it", C, all)
	close(B)
	close(C)
end

-- 2. distinct Designs ------------------------------------------------------------------------
do
	local T = design("dT")
	T.source.copy({ "dT-r" })
	S.source.copy({ "dS-r" })
	local A = mount(S, { x = 0, y = 0, zoom = 1 })
	local C = mount(T, { x = 0, y = 0, zoom = 1 })
	routes("p08", "distinct Designs: Ctrl+V on the first", A, { A, C })
	T.source.copy({ "dT-r" })
	routes("p08", "distinct Designs: Ctrl+V on the second", C, { A, C })
	close(A)
	close(C)
end

-- 3. the palette's Import SVG file: per editor, late answers -----------------------------------
local function deferred(): any
	local p: any = { done = false }
	function p:after(ok, err)
		self.ok, self.err = ok, err
		return self
	end
	function p:resolve(v)
		self.done = true
		if self.ok then
			self.ok(v)
		end
	end
	return p
end
local picks, reads = {}, {}
rawset(Pan.ui, "open_files", function(_o)
	local p = deferred()
	table.insert(picks, p)
	return p
end)
rawset(Pan.ui, "read_file", function(_f)
	local p = deferred()
	table.insert(reads, p)
	return p
end)
local function action(e: any, label: string): any
	local acts = {}
	Ext.actions(e.ctx, acts)
	for _, a in acts do
		if a.label == label then
			return a
		end
	end
	return nil
end
local function top_ids(d: any): { [string]: any }
	local out = {}
	for _, n in d.design.doc.children do
		out[n.id] = n
	end
	return out
end
local function added_since(d: any, before: { [string]: any }): { any }
	local out = {}
	for id, n in top_ids(d) do
		if not before[id] then
			table.insert(out, n)
		end
	end
	return out
end
do
	plain_clipboard()
	local A = mount(S, { x = 0, y = 0, zoom = 1 })
	local B = mount(S, { x = -600, y = -400, zoom = 1 })
	local imp = action(A, "Import SVG file")
	check("p08", "palette has Import SVG file", imp ~= nil)
	if imp then
		-- (a) answered while both are open: one import, placed in A's view
		local before, e0 = top_ids(S), #S.edits
		imp.run()
		picks[#picks]:resolve({ { name = "logo.svg" } })
		reads[#reads]:resolve(SVG)
		Fake.tick()
		local new = added_since(S, before)
		local eds = {}
		for i = e0 + 1, #S.edits do
			table.insert(eds, S.edits[i])
		end
		check("p08", "import with both open: one edit", #eds == 1 and eds[1].label == "Import SVG", labels(eds))
		local n = new[1]
		check("p08", "import with both open: one layer, named after the file", #new == 1 and n.name == "logo", #new)
		-- A's view is at the origin, B's 600 x 400 away: the layer is near A's
		check("p08", "import with both open: placed in A's view, not B's", n and math.abs((n.x or 0)) < 300 and math.abs((n.y or 0)) < 300,
			n and `{n.x}, {n.y}`)
		-- (b) the file arrives after A closed: nothing, in either tab
		before, e0 = top_ids(S), #S.edits
		imp.run()
		picks[#picks]:resolve({ { name = "late.svg" } })
		close(A)
		reads[#reads]:resolve(SVG)
		Fake.tick()
		check("p08", "import answered after its tab closed: no edit", #S.edits == e0, labels({ table.unpack(S.edits, e0 + 1) }))
		check("p08", "import answered after its tab closed: no toast there", #A.toasts == 0, #A.toasts)
		-- and nothing is left for the next Ctrl+V in the other tab
		S.source.copy({ "dS-r" })
		plain_clipboard()
		local ctxs, edits = paste_on(B)
		check("p08", "after a late import: Ctrl+V on B is B's own paste", #edits == 1 and edits[1].label == "Paste" and #ctxs == 1 and ctxs[1] == B.ctx,
			labels(edits) .. " " .. names(ctxs, { A, B }))
		-- (c) the picker answers after its tab closed
		local A2 = mount(S, { x = 0, y = 0, zoom = 1 })
		local imp2 = action(A2, "Import SVG file")
		e0 = #S.edits
		local r0 = #reads
		imp2.run()
		close(A2)
		picks[#picks]:resolve({ { name = "x.svg" } })
		check("p08", "picker answered after its tab closed: no file read, no edit", #reads == r0 and #S.edits == e0, `{#reads - r0} reads`)
	end
	close(B)
end

-- 4. the palette's Paste SVG: forced only in its own tab, never left over ----------------------
do
	local A = mount(S, { x = 0, y = 0, zoom = 1 })
	local B = mount(S, { x = -600, y = -400, zoom = 1 })
	local row = action(A, "Paste SVG")
	check("p08", "palette has Paste SVG", row ~= nil)
	if row then
		-- the Lab copied since the SVG was put on the clipboard (its mark is on it)
		Fake.clip = { text = SVG, types = { [CanvasP08.LAB_CLIP] = "own" } }
		pcall(function()
			require("./media_clipboard").last_mark = "own"
		end)
		-- interactions were copied last: A's Canvas pastes them, not the SVG
		IaClip.put({ { id = "x", interactions = {} } })
		S.source.selection:set({})
		local e0 = #S.edits
		row.run()
		Fake.tick()
		local svg_edits = 0
		for i = e0 + 1, #S.edits do
			if S.edits[i].label == "Paste SVG" then
				svg_edits += 1
			end
		end
		check("p08", "Paste SVG while interactions are newer: no SVG edit", svg_edits == 0, labels({ table.unpack(S.edits, e0 + 1) }))
		IaClip.layers_copied()
		S.source.copy({ "dS-r" })
		Fake.clip = { text = SVG, types = { [CanvasP08.LAB_CLIP] = "own" } }
		pcall(function()
			require("./media_clipboard").last_mark = "own"
		end)
		local ctxs, edits = paste_on(B)
		check("p08", "then Ctrl+V on B: the Lab's own paste, no SVG left forced", #edits == 1 and edits[1].label == "Paste", labels(edits))
		-- and the action itself, in A: one SVG paste, in A's view
		Fake.clip = { text = SVG, types = { [CanvasP08.LAB_CLIP] = "own" } }
		S.source.selection:set({})
		local before = top_ids(S)
		e0 = #S.edits
		row.run()
		Fake.tick()
		local new = added_since(S, before)
		check("p08", "Paste SVG in A: one edit", #S.edits == e0 + 1 and S.edits[#S.edits].label == "Paste SVG", labels({ table.unpack(S.edits, e0 + 1) }))
		check("p08", "Paste SVG in A: placed in A's view", #new == 1 and math.abs(new[1].x or 0) < 300 and math.abs(new[1].y or 0) < 300,
			new[1] and `{new[1].x}, {new[1].y}`)
		local _ = ctxs
	end
	close(A)
	close(B)
end

-- 5. lane 14: a paste with library dependencies asks in the tab it was made in --------------------
if has14 then
	S.source.copy({ "dS-r" })
	plain_clipboard()
	local A = mount(S, { x = 0, y = 0, zoom = 1 })
	local B = mount(S, { x = -600, y = -400, zoom = 1 })
	plan_reply = { conflicts = { { name = "color" } }, libraries = { { lid = "L1", name = "Kit" } } }
	local ctxs, edits = paste_on(A)
	local da, db = LNav.dialog_peek(A.key), LNav.dialog_peek(B.key)
	check("p14", "library paste from A's Canvas: the dialog opens in A", da ~= nil and da.kind == "paste", da and da.kind)
	check("p14", "library paste from A's Canvas: not in B", db == nil, db and db.kind)
	check("p14", "library paste: no edit until it is answered", #edits == 0, labels(edits))
	check("p08", "library paste: the hub saw A once", #ctxs == 1 and ctxs[1] == A.ctx, names(ctxs, { A, B }))
	close(A)
	check("p14", "A closed: its dialog went with it, B has none", LNav.dialog_peek(B.key) == nil)
	plan_reply = { same = true }
	routes("p08", "after A's dialog closed with it: Ctrl+V on B", B, { A, B })
	close(B)
end

local failed, by = 0, {}
for _, r in results do
	by[r.group] = by[r.group] or { 0, 0 }
	by[r.group][1] += 1
	if not r.ok then
		failed += 1
		by[r.group][2] += 1
		print(`FAIL {r.group} {r.what}` .. (if r.got ~= nil then ": " .. tostring(r.got) else ""))
	end
end
local parts = {}
for _, g in { "p08", "p14" } do
	if by[g] then
		table.insert(parts, `{g} {by[g][1] - by[g][2]}/{by[g][1]}`)
	end
end
print("twotab " .. table.concat(parts, ", ") .. (if has14 then "" else " (lane 14 not applied)"))
if failed > 0 then
	error(failed .. " failed", 0)
end
