--!nonstrict
-- Lane 12's Ctrl+V with no clipboard text and no picture: the board's own paste, which must go
-- through lane 14's library paste (dependencies, variable conflicts, its dialog in the editor that
-- pasted) like the Shell's and Canvas's pastes, at the key's target and page, once, and never in a
-- closed tab. Under lane 08's fake host: the real patched Canvas, lane 01's extension hub, lane 14's
-- Dialogs and library_nav when present, edits applied to a real Design with the engine's ops.
-- A mount does what the patched Shell does: lane 08's editor registration, lane 12's editor hooks
-- (tab/p12_host.luau, when the assembly has them), lane 14's Dialogs and the Canvas with its editor.
-- Copied into an assembly's tab/ by tests/p12_libpaste_test.py:
--   luau tab/p12_libpaste_harness.luau
-- Groups: "fix" fails before lane 12's fix (the bypass), "keep" holds before and after.

local Fake = require("../p08_fake")
local Pan = Fake.Pan
local state = Pan.state

local Edit = require("../engine/edit")
local Ops = require("../engine/ops")
local Text = require("../engine/text")
local U = require("../engine/util")
local Svc = require("../engine/ext/p12_media")
Text.use(function(s, o)
	return #s * o.size * 0.5, o.size * 1.25
end)

local CanvasP08 = require("./canvas_p08")
local Canvas = require("./canvas")
local Media = require("./media_clipboard")
local okl, Libraries = pcall(require, "./libraries")
local okn, LNav = pcall(require, "./library_nav")
local has14 = okl and okn and type(Libraries) == "table" and type(Libraries.Dialogs) == "function"
local has21 = pcall(require, "./fig_flow")
Media.encode = function(_bitmap, done)
	done("UE5H", 12, 8)
end

local results = {}
local function check(group: string, what: string, ok: any, got: any?)
	table.insert(results, { group = group, what = what, ok = ok and true or false, got = got })
end

-- the system clipboard's picture: answered at once, or held until the test resolves it
local held = {}
local delay = false
Pan.ui.clipboard.read_image = function()
	if not delay then
		return Fake.promise(Fake.clip.image)
	end
	local p: any = {}
	function p:after(ok, err)
		self.ok, self.err = ok, err
		return self
	end
	function p:resolve(v)
		if self.ok then
			self.ok(v)
		end
	end
	table.insert(held, p)
	return p
end

Fake.results.p12_svg = { node = { type = "frame", name = "Pasted SVG", width = 40, height = 20, children = {} }, w = 40, h = 20 }
Fake.results.image_put = { key = "k1", w = 12, h = 8 }
Fake.results.fig_paste = { ids = { "fig1" }, kind = "figma" }
Fake.results.page_view = { current = "p1" }
Fake.handlers.p12_clip = function(args)
	local clip, why = Svc.read_clip(Fake.json_decode, args.text)
	if not clip then
		error("bad_params: " .. tostring(why), 0)
	end
	return { clip = clip }
end

-- one Design, one shared source (two tabs share it) ---------------------------------------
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
local plan_fail = false
local lib_calls = {}
local S: any = { did = "dS", edits = {} }
S.design = { did = "dS", doc = { children = {
	{ id = "dS-f", type = "frame", name = "Frame", x = 0, y = 0, width = 300, height = 200, children = {} },
	{ id = "dS-r", type = "rectangle", name = "Rect", x = 400, y = 0, width = 40, height = 40, fill = "#FF0000" },
} } }
do
	local roots = state(roots_of(S.design))
	roots.rev = 1
	local live = {}
	function roots:set_live(ri, l)
		live[ri] = l or nil
	end
	function roots:live_at(ri)
		return live[ri] ~= nil
	end
	local source: any = { did = "dS", roots = roots, selection = state({}), dark = state(false), flashes = state({}), page = state("p1") }
	function source.edit(ops, label, eo)
		local rec = { ops = ops, label = label }
		table.insert(S.edits, rec)
		local dr = Edit.draft(S.design)
		local before = U.deep_copy(S.design.doc)
		local ok, made = pcall(Ops.run, dr, ops)
		if not ok then
			S.design.doc = before
			rec.err = if type(made) == "table" and made.draft_error then made.draft_error else tostring(made)
		else
			roots:set(roots_of(S.design))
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
		local ok, clip = pcall(Ops.clip, Edit.draft(S.design), ids)
		if ok then
			Ops.clipboard = clip
		end
		if done then
			done(ok)
		end
	end
	source.undo = function() end
	source.redo = function() end
	-- lane 14's library calls: the paste plan as the test sets it, library_paste recorded
	function source.lib_call(name, args, ok, fail)
		table.insert(lib_calls, { name = name, args = args })
		if name == "paste_plan" then
			if plan_fail then
				if fail then
					fail("no plan")
				end
			elseif ok then
				ok(plan_reply)
			end
		elseif name == "library_paste" and ok then
			ok({ ids = {} })
		end
	end
	S.source = source
end
local source = S.source

-- editors: what the patched Shell does per mount --------------------------------------------
local n_editors = 0
local function mount(): any
	n_editors += 1
	local e: any = { name = "e" .. n_editors, toasts = {}, cleanups = {} }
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
	-- (lane 12's Shell patch: the editor's hooks, released when it unmounts)
	local okh, Host = pcall(function()
		return require("./p12_host")
	end)
	if okh and type(Host) == "table" and type(Host.attach) == "function" then
		table.insert(e.cleanups, Host.attach(e.ctx))
	end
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
	e.api.view:set({ x = 0, y = 0, zoom = 1 })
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

-- one Ctrl+V on `e`'s focused Canvas; what it did -------------------------------------------
local mark = { e = 0, l = 0, c = 0 }
local function begin()
	mark = { e = #S.edits, l = #lib_calls, c = #Fake.calls }
end
local function since(): ({ any }, { [string]: number }, { [string]: number })
	local eds, libs, calls = {}, {}, {}
	for i = mark.e + 1, #S.edits do
		table.insert(eds, S.edits[i])
	end
	for i = mark.l + 1, #lib_calls do
		libs[lib_calls[i].name] = (libs[lib_calls[i].name] or 0) + 1
	end
	for i = mark.c + 1, #Fake.calls do
		calls[Fake.calls[i].name] = (calls[Fake.calls[i].name] or 0) + 1
	end
	return eds, libs, calls
end
local function last_lib(name: string): any
	for i = #lib_calls, mark.l + 1, -1 do
		if lib_calls[i].name == name then
			return lib_calls[i].args
		end
	end
	return nil
end
local function labels(eds: { any }): string
	local out = {}
	for _, x in eds do
		-- (a Lab clip pasted as the board's "Paste" is marked; SVG and pictures paste clips of their own)
		local clip = x.label == "Paste" and x.ops and x.ops[1] and x.ops[1].clip
		table.insert(out, tostring(x.label) .. (if clip then "+clip" else "") .. (if x.err then "(failed)" else ""))
	end
	return "[" .. table.concat(out, ",") .. "]"
end
local function ctrl_v(e: any)
	begin()
	e.board.on_key({ key = "v", shift = false, ctrl = true, alt = false, meta = false, cmd = true, repeat_ = false, editing = false })
	Fake.tick()
end
local function dialog(e: any): any
	return if has14 and e.key then LNav.dialog_peek(e.key) else nil
end

source.copy({ "dS-r" }) -- (the service clipboard has layers; the system clipboard is empty)
local EMPTY = {}

-- 1. empty clipboard, library conflicts: the dialog in the pasting tab, nothing before it ------
local A, B = mount(), mount()
if has14 then
	plan_reply = { conflicts = { { name = "color" } }, libraries = { { lid = "L1", name = "Kit" } } }
	Fake.clip = EMPTY
	ctrl_v(A)
	local eds, libs = since()
	check("fix", "empty clipboard, conflicts: the library plan is asked once", libs.paste_plan == 1, libs.paste_plan)
	check("fix", "empty clipboard, conflicts: the dialog opens in A", dialog(A) ~= nil and dialog(A).kind == "paste", dialog(A) and dialog(A).kind)
	check("fix", "empty clipboard, conflicts: not in B", dialog(B) == nil)
	check("fix", "empty clipboard, conflicts: no edit before it is answered", #eds == 0, labels(eds))
	-- cancelled: nothing, ever
	LNav.dialog_close(A.key)
	Fake.tick()
	eds, libs = since()
	check("fix", "cancelled: no edit, no library paste", #eds == 0 and (libs.library_paste or 0) == 0, labels(eds))
	-- the same from B: B's dialog
	ctrl_v(B)
	check("fix", "two tabs on one source: Ctrl+V on B asks in B", dialog(B) ~= nil and dialog(A) == nil)
	LNav.dialog_close(B.key)

	-- 2. dependencies without conflicts: lane 14's library paste, into the selected frame
	plan_reply = { conflicts = {}, libraries = {}, deps = 1 }
	source.selection:set({ "dS-f" })
	ctrl_v(A)
	eds, libs = since()
	local args = last_lib("library_paste")
	check("fix", "dependencies: one library paste, no plain edit", libs.library_paste == 1 and #eds == 0, labels(eds) .. " " .. tostring(libs.library_paste))
	check("fix", "dependencies: into the selected frame, on the open page", args and args.into == "dS-f" and args.page == "p1", args and `{args.into} {args.page}`)
	source.selection:set({})
end

-- 3. a paste from this Design (or no plan): the plain paste, once ---------------------------
plan_reply = { same = true }
Fake.clip = EMPTY
ctrl_v(A)
do
	local eds = since()
	check("keep", "empty clipboard, same Design: one plain paste", #eds == 1 and eds[1].label == "Paste" and not eds[1].err, labels(eds))
end
plan_fail = true
ctrl_v(A)
do
	local eds = since()
	check("keep", "empty clipboard, no plan: one plain paste", #eds == 1 and eds[1].label == "Paste" and not eds[1].err, labels(eds))
end
plan_fail = false

-- 4. a late empty clipboard: the key's target and page; nothing in a closed tab ---------------
delay = true
source.selection:set({ "dS-f" })
Fake.clip = EMPTY
ctrl_v(A)
source.selection:set({ "dS-r" })
source.page:set("p9")
held[#held]:resolve(nil)
Fake.tick()
do
	local eds = since()
	local op = eds[1] and eds[1].ops and eds[1].ops[1]
	check("keep", "late empty clipboard: one paste", #eds == 1 and eds[1].label == "Paste", labels(eds))
	check("fix", "late empty clipboard: into the frame selected at the key", op and op.into == "dS-f", op and tostring(op.into))
	check("fix", "late empty clipboard: on the page open at the key", op and op.page == "p1", op and tostring(op.page))
end
if has14 then
	plan_reply = { conflicts = {}, libraries = {}, deps = 1 }
	source.selection:set({ "dS-f" })
	source.page:set("p1")
	ctrl_v(A)
	source.selection:set({})
	source.page:set("p9")
	held[#held]:resolve(nil)
	Fake.tick()
	local eds, libs = since()
	local args = last_lib("library_paste")
	check("fix", "late, with dependencies: one library paste", libs.library_paste == 1 and #eds == 0, labels(eds))
	check("fix", "late, with dependencies: the key's frame and page", args and args.into == "dS-f" and args.page == "p1", args and `{args.into} {args.page}`)
	plan_reply = { conflicts = { { name = "color" } }, libraries = {} }
	ctrl_v(B)
	held[#held]:resolve(nil)
	Fake.tick()
	check("fix", "late, with conflicts: the dialog in B after the page changed", dialog(B) ~= nil and dialog(A) == nil)
	LNav.dialog_close(B.key)
	plan_reply = { same = true }
end
source.selection:set({})
source.page:set("p1")
-- its tab closes before the clipboard answers
do
	local C = mount()
	Fake.clip = EMPTY
	ctrl_v(C)
	close(C)
	held[#held]:resolve(nil)
	Fake.tick()
	local eds, libs = since()
	check("fix", "tab closed before an empty clipboard answered: no edit", #eds == 0, labels(eds))
	check("fix", "tab closed: no library plan asked", (libs.paste_plan or 0) == 0, libs.paste_plan)
	check("keep", "tab closed: no dialog in the open tabs", dialog(A) == nil and dialog(B) == nil)
	local D = mount()
	ctrl_v(D)
	close(D)
	held[#held]:resolve({ w = 12, h = 8 })
	Fake.tick()
	eds = since()
	check("fix", "tab closed before a picture answered: no edit", #eds == 0, labels(eds))
end
delay = false

-- 5. the other clipboards are unchanged: one edit each, no library plan ------------------------
plan_reply = { conflicts = { { name = "color" } }, libraries = {} } -- (would ask, if reached)
local SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#f00"/></svg>'
local function one(name: string, clip: any, want: string, plan: number?)
	Fake.clip = clip
	ctrl_v(A)
	local eds, libs, calls = since()
	local got = labels(eds)
	if want == "fig_paste" then
		check("keep", name .. ": Figma layers pasted once, no edit", (calls.fig_paste or 0) == 1 and #eds == 0, got)
	else
		check("keep", name .. ": one edit, " .. want, #eds == 1 and labels(eds) == "[" .. want .. "]", got)
	end
	check("keep", name .. ": library plan asked " .. tostring(plan or 0) .. " time(s)", (libs.paste_plan or 0) == (plan or 0), libs.paste_plan)
	return eds, calls
end
one("SVG text", { text = SVG }, "Paste SVG")
one("picture", { image = { w = 12, h = 8 } }, "Paste image")
one("SVG and picture", { text = SVG, image = { w = 12, h = 8 } }, "Paste SVG")
if has21 then
	local FIGMA = '<meta charset="utf-8"><span data-metadata="<!--(figmeta)eyJ9(/figmeta)-->"></span><span data-buffer="<!--(figma)ZmlnLWtpd2kAAAA(/figma)-->"></span>'
	one("Figma", { html = FIGMA, text = SVG }, "fig_paste")
end
local CLIP = Fake.json_encode({ zeronDesignClip = 1, source = "d0", nodes = { { type = "rectangle", id = "x1", name = "R" } },
	detached = { { type = "rectangle", id = "x1", name = "R" } }, boxes = { { 10, 10, 20, 20 } }, tokens = {} })
local _, calls = one("another window's Lab clip", { types = { [Media.MARK] = CLIP }, text = SVG }, "Paste+clip")
check("keep", "another window's Lab clip: read once in the service", (calls.p12_clip or 0) == 1, calls.p12_clip)
-- this window's own copy: the board's paste (lane 14's Canvas wrap asks once, then its dialog)
Media.last_mark = CLIP
if has14 then
	Fake.clip = { types = { [Media.MARK] = CLIP }, text = SVG }
	ctrl_v(A)
	local eds, libs = since()
	check("keep", "own Lab clip with conflicts: the Canvas's library paste asks in A, no edit", libs.paste_plan == 1 and #eds == 0 and dialog(A) ~= nil, labels(eds))
	LNav.dialog_close(A.key)
end
plan_reply = { same = true }
one("own Lab clip", { types = { [Media.MARK] = CLIP }, text = SVG }, "Paste", if has14 then 1 else 0)
Media.last_mark = nil
one("plain text", { text = "hello" }, "Paste", if has14 then 1 else 0)

close(A)
close(B)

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
for _, g in { "fix", "keep" } do
	if by[g] then
		table.insert(parts, `{g} {by[g][1] - by[g][2]}/{by[g][1]}`)
	end
end
print("libpaste " .. table.concat(parts, ", ") .. (if has14 then "" else " (lane 14 not applied)") .. (if has21 then "" else " (lane 21 not applied)"))
if failed > 0 then
	error(failed .. " failed", 0)
end
